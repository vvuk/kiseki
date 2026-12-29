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
//! * **Pin `j`** (scheduled toggles, `kiseki/pin/toggle`): the build's spare
//!   pins (`spare-pins`) in the order given, and nothing else (zero
//!   pins by default). `led`s belong to the firmware (status patterns; user
//!   decision 2026-11-26, the first `led` is the status LED, others stay
//!   untouched); `heater` and `pwm-output` are safety-relevant power outputs and an
//!   `output` (e.g. `PS-ON`, meant to switch an external PSU) is left to a
//!   later config-named-output mechanism, so none of them is a toggle pin.
//!   Spare pins are a device-instance choice and are NOT covered by the
//!   board hash. PROPOSED (docs/decisions.md).
//! * **Input `k`** (trigger conditions, `Pins::read_input`): the device's
//!   input table (`kiseki_board::Device::input_table`, shared with the
//!   host): every `input` resource in board order (SKR: 0 X-STOP, 1 Y-STOP,
//!   2 Z-STOP, 3 E0-STOP, 4 PWR-DET, 5 SD-DET), then every free header
//!   signal pin, at most 32. Covered by the board hash and the reported
//!   link. Every input boots released (input, MCU pull off); the host
//!   configures the pull of the ones it uses at run time
//!   (`kiseki/input/cfg`). A slot whose pin is a build-time spare output
//!   pin (`spare-pins`) or the build-time status pin
//!   (`status-pin`) keeps its index but is unavailable, so the
//!   indices do not depend on those unhashed options. PROPOSED.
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
//! * every `heater` and `pwm-output` is **held at its inactive level** (driven
//!   push-pull right after HAL init, kept so for the life of the image);
//! * every `output` (e.g. `PS-ON`: a generic output intended to drive an
//!   external PSU; its polarity is the printer config's business, not the
//!   board's) is **explicitly left hi-Z** (input, no pull) until a config
//!   assigns it: driving it either way could switch a PSU.

use kiseki_board::Target;
use kiseki_board::model::{
    BusKind, DriverKind, HeaderPinKind, LinkKind, Pin, Pull, ResourceKind, UartMode,
};
use kiseki_board::rtd::RtdBus;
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
    /// The socket's dedicated single-wire line (board `driver "socket" {
    /// comm-pin }`, or a soldered TMC2209's own line, `driver "tmc2209" {
    /// comm-pin address= }`), if any: the line or chip select of the
    /// motor's table entry, else idle (input with pull-up).
    pub comm_pin: Option<String>,
    /// The board drives the line high between transfers (`comm-pin
    /// idle="driven"` on a soldered TMC2209): its line entry is taken
    /// driven (`crate::drivers::line_driven`), STM32F4 only.
    pub line_driven: bool,
    /// A soldered SPI driver's chip select (board `driver "tmc5160" {
    /// spi-bus cs= }`): the motor reports `DriverInfo { Tmc5160, 0 }`.
    pub spi_cs: Option<String>,
    /// The socket's line can be an SPI module's chip select (the socket
    /// names an SPI bus): a `tmc5160` socket module is allowed there.
    pub socket_spi: bool,
    /// Left unused by this build ([`park_motors`]): an inert slot that
    /// keeps its index; ENABLE held inactive, STEP left at its safe level,
    /// DIR never configured, reported unavailable.
    pub unused: bool,
    /// The motor's entry in the driver table ([`driver_table`]; `None`
    /// before it ran, for plain STEP/DIR and for an unused motor).
    pub driver: Option<DriverEntry>,
    /// The state of the comm pin while no driver entry uses it
    /// ([`comm_pin_idle`]; `pull-up` unless the config says otherwise).
    pub comm_idle: kiseki_board::build_options::CommPinIdle,
}

/// One entry of the build-time driver table: the register-bus driver of a
/// motor, from the board file and the printer config's socket modules
///.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DriverEntry {
    /// The chip.
    pub kind: kiseki_proto::DriverKind,
    /// TMC2209 address 0..=3 (0 for an SPI chip).
    pub address: u8,
    /// How it is reached (never [`Route::None`] in an entry).
    pub route: Route,
}

pub use crate::driver_route::Route;

/// The single-wire UART shared by the motors' drivers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriverBus {
    /// Bus name (`"TMC-UART-BUS"`).
    pub name: String,
    /// Peripheral (`"USART4"`).
    pub periph: String,
    /// How the pins are wired.
    pub wiring: BusWiring,
    /// The board drives the line high between datagrams (`idle "driven"`
    /// on a single-wire bus): `driver_bus.rs` `F1HalfDuplex`, STM32F103
    /// only.
    pub driven: bool,
}

/// Driver bus wiring.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BusWiring {
    /// `"single-wire-resistor"`: TX through a resistor onto the line, RX
    /// taps it (full duplex, own echo read back).
    Resistor {
        /// TX pin.
        tx: String,
        /// RX pin.
        rx: String,
    },
    /// `"single-wire"` on the USART's TX pin: half duplex (HDSEL).
    HalfDuplexTx(String),
    /// `"single-wire"` on the USART's RX pin: half duplex with TX/RX
    /// swapped (CR2.SWAP + CR3.HDSEL), so the RX-capable pin transmits too.
    HalfDuplexRx(String),
}

/// One exposed output pin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutPin {
    /// Resource name or spare-pin reference (`"HB"`, `"IO.1"`).
    pub name: String,
    /// The pin.
    pub sig: Sig,
}

/// Everything the firmware drives, in index order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resources {
    /// Motors by index.
    pub motors: Vec<Motor>,
    /// Exposed output pins by index (spare pins only).
    pub pins: Vec<OutPin>,
    /// Heaters, then PWM outputs: held at their inactive level from boot, driven
    /// only by fw-core's thermal logic (heater `i` = `held[i]`, PWM output `j` =
    /// `held[heaters + j]`), never exposed as toggle pins.
    pub held: Vec<OutPin>,
    /// Number of heaters at the front of `held`.
    pub heaters: usize,
    /// Number of pins at the end of `held` that are held inactive but are
    /// no PWM output of this build (the board's PWM outputs in a `test-pwm-outputs`
    /// image): PWM outputs are `held[heaters..held.len() - parked]`.
    pub parked: usize,
    /// Per PWM output (same order): hardware PWM channel, `None` for software
    /// PWM (the board file's `pwm=`; [`hw_pwm`] checks it for this build).
    pub hw_pwm: Vec<Option<PwmChannel>>,
    /// Addressable LED data lines with a timer function (board
    /// `neopixel ... timer=`, in order; [`neopixel`] checks them for this
    /// build and keeps the one it drives).
    pub neopixels: Vec<Neopixel>,
    /// ADC channels (board `thermistor`s in order; with an RTD converter
    /// the ones the config uses): (name, pin).
    pub adc: Vec<(String, String)>,
    /// The RTD converters, whose channels follow ([`rtd_bus`]).
    pub rtd: Option<RtdBus>,
    /// `output`s: left hi-Z (input, no pull), never driven.
    pub hiz: Vec<OutPin>,
    /// Digital inputs by index.
    pub inputs: Vec<InPin>,
    /// Driver register bus, if any motor has one.
    pub driver_bus: Option<DriverBus>,
    /// The SPI bus of the SPI drivers and socket modules, if any motor has
    /// one (one per board).
    pub driver_spi: Option<DriverSpiBus>,
}

/// The SPI bus of SPI drivers (ksk-fu66, ksk-4jik).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriverSpiBus {
    /// Bus name.
    pub name: String,
    /// Hardware SPI peripheral; `None`: bit-banged on the pins (`peripheral="none"`).
    pub periph: Option<String>,
    /// SCK pin.
    pub sck: String,
    /// MISO pin.
    pub miso: String,
    /// MOSI pin.
    pub mosi: String,
}

/// A PWM output's hardware PWM channel: timer, channel and the pin's alternate
/// function (from `kiseki_board::timers`), frequency.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PwmChannel {
    /// Timer number (`TIM15` -> 15).
    pub timer: u8,
    /// Channel 1..=4.
    pub channel: u8,
    /// GPIO alternate function number.
    pub af: u8,
    /// PWM frequency, Hz.
    pub hz: u32,
}

/// An addressable LED data line: the pin and the timer output that
/// produces the waveform (alternate function from `kiseki_board::timers`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Neopixel {
    /// Resource name.
    pub name: String,
    /// The pin.
    pub pin: String,
    /// Timer number.
    pub timer: u8,
    /// Channel 1..=4.
    pub channel: u8,
    /// The complementary output (`CHyN`).
    pub n: bool,
    /// GPIO alternate function number.
    pub af: u8,
}

/// One digital input slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InPin {
    /// Board name (`"X-STOP"`, `"Z-PROBE.2"`).
    pub name: String,
    /// MCU pin.
    pub pin: String,
    /// Board's external pull (informational; the host sets the MCU pull).
    pub external_pull: Pull,
    /// `false`: the pin is a spare output pin of this build.
    pub available: bool,
}

/// An STM32 pin as (GPIO port index, A = 0, and pin number), e.g. `PB13`
/// -> (1, 13). Any other name (an RP2040 `GPIO<n>`) is `None`: the board
/// loader refuses a name of the wrong chip family, and this does not map
/// one either.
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

/// An RP2040 pin `GPIO<n>` (n 0..=29) as its pin number in the one 30-pin
/// bank (no port letter). Canonical digits only (`GPIO05` and `GPIO+5` are
/// not pin names); an STM32 name is `None`.
pub fn bank_pin(pin: &str) -> Option<u8> {
    let digits = pin.strip_prefix("GPIO")?;
    let n: u8 = digits.parse().ok().filter(|n| *n <= 29)?;
    (n.to_string() == digits).then_some(n)
}

/// The RP2040's safe levels as two SIO masks (bit n = `GPIOn`): `high`
/// for `GPIO_OUT_SET`, `low` for `GPIO_OUT_CLR`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SafeWords {
    /// Pins whose safe level is high.
    pub high: u32,
    /// Pins whose safe level is low.
    pub low: u32,
}

/// The safe levels of an RP2040 image, from its board file and link: every
/// stepper's ENABLE and STEP inactive, every heater and pwm-output
/// inactive, every neopixel data line low, and with a CAN link CAN TX high,
/// which leaves the bus free (`kiseki-fw-rp`'s `__pre_init` and its forcing
/// paths drive exactly these pins). DIR, inputs, `output`s and the status
/// LED are not in it. Errors: a pin that is not `GPIO0`..`GPIO29`, or one
/// pin at both levels.
pub fn rp2040_safe_words(device: &kiseki_board::Device<'_>) -> Result<SafeWords, String> {
    let tx = match &device.link.kind {
        LinkKind::Can { tx, .. } => Some((device.link.name.as_str(), tx.as_str(), true)),
        _ => None,
    };
    rp2040_safe_words_of(rp2040_safe_pins(device.board).into_iter().chain(tx))
}

/// The board's pins [`rp2040_safe_words`] drives, as (resource name, pin
/// name, safe level high), in board-file order.
pub fn rp2040_safe_pins(board: &kiseki_board::Board) -> Vec<(&str, &str, bool)> {
    let mut v = Vec::new();
    for r in &board.resources {
        match &r.kind {
            ResourceKind::Stepper(s) => {
                // Inactive level: high when active-low.
                v.push((r.name.as_str(), s.enable.pin.as_str(), s.enable.active_low));
                v.push((r.name.as_str(), s.step.pin.as_str(), s.step.active_low));
            }
            ResourceKind::Heater(o) | ResourceKind::PwmOutput(o) => {
                v.push((r.name.as_str(), o.pin.as_str(), o.active_low));
            }
            ResourceKind::Neopixel { pin, .. } => v.push((r.name.as_str(), pin.as_str(), false)),
            _ => {}
        }
    }
    v
}

/// The pins (bit n = `GPIOn`) every fault forces in every RP2040 image,
/// whatever its step output and edges: driver enables, heaters and PWM
/// outputs. The image checks its masks against it at compile time.
pub fn rp2040_release_pins(board: &kiseki_board::Board) -> u32 {
    let pins = board.resources.iter().filter_map(|r| match &r.kind {
        ResourceKind::Stepper(s) => bank_pin(s.enable.pin.as_str()),
        ResourceKind::Heater(o) | ResourceKind::PwmOutput(o) => bank_pin(o.pin.as_str()),
        _ => None,
    });
    pins.fold(0, |w, n| w | 1 << n)
}

/// The STEP pins (bit n = `GPIOn`) a fault leaves at their level in an
/// RP2040 image: every motor's if every STEP edge is a step, else none.
pub fn rp2040_step_pins_kept(motors: &[Rp2040Motor], both_edges: bool) -> u32 {
    if !both_edges {
        return 0;
    }
    motors.iter().fold(0, |w, m| w | 1 << m.step.0)
}

/// The two SIO masks of (resource name, pin name, safe level high)
/// triples. Errors: a pin that is not `GPIO0`..`GPIO29`, or one pin at
/// both levels.
pub fn rp2040_safe_words_of<'a>(
    pins: impl IntoIterator<Item = (&'a str, &'a str, bool)>,
) -> Result<SafeWords, String> {
    let mut w = SafeWords::default();
    for (name, pin, high) in pins {
        let n = bank_pin(pin).ok_or_else(|| format!("`{name}`: {pin} is not GPIO0..GPIO29"))?;
        let bit = 1u32 << n;
        let (same, other) = if high {
            (&mut w.high, w.low)
        } else {
            (&mut w.low, w.high)
        };
        if other & bit != 0 {
            return Err(format!("`{name}`: {pin} is safe at both levels"));
        }
        *same |= bit;
    }
    Ok(w)
}

/// [`rp2040_neopixel`]'s result: the chain (name, GPIO number) and the
/// warnings.
pub type Rp2040Neopixel = (Option<(String, u8)>, Vec<String>);

/// The LED chain an RP2040 image drives (`kiseki-fw-rp`'s `neopixel.rs`):
/// the board's first `neopixel`, as (name, GPIO number), and a warning for
/// each further one (its data line only rests low: [`rp2040_safe_words`]
/// holds every `neopixel` pin low). Any GPIO works: the PIO reaches every
/// pin (RP2040 datasheet 2.19.2, Table 280: F6 PIO0, F7 PIO1 on GPIO0 to
/// GPIO29). Error: a pin that is not `GPIO0`..`GPIO29`.
pub fn rp2040_neopixel(board: &kiseki_board::Board) -> Result<Rp2040Neopixel, String> {
    let mut chain = None;
    let mut warn = Vec::new();
    for r in &board.resources {
        let ResourceKind::Neopixel { pin, .. } = &r.kind else {
            continue;
        };
        let n = bank_pin(pin.as_str())
            .ok_or_else(|| format!("neopixel `{}`: {pin} is not GPIO0..GPIO29", r.name))?;
        match &chain {
            None => chain = Some((r.name.clone(), n)),
            Some((first, _)) => warn.push(format!(
                "neopixel `{}`: this firmware drives one chain per device (`{first}`); the pin stays low",
                r.name
            )),
        }
    }
    Ok((chain, warn))
}

/// One motor of an RP2040 image (`kiseki-fw-rp`), pins as `GPIOn` numbers
/// of the one SIO bank ([`bank_pin`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rp2040Motor {
    /// Resource name (`"X"`).
    pub name: String,
    /// STEP pin and whether it is active low.
    pub step: (u8, bool),
    /// DIR pin and whether it is active low (active = positive steps).
    pub dir: (u8, bool),
    /// ENABLE pin and whether it is active low.
    pub enable: (u8, bool),
    /// TMC2209 address on the image's driver bus or line ([`Rp2040Drivers`]);
    /// `None` for a plain STEP/DIR driver and for an unused motor.
    pub driver_address: Option<u8>,
    /// Left unused by this build (`unused-motors`): the index is kept,
    /// ENABLE and STEP stay at their safe levels (the boot code's masks,
    /// [`rp2040_safe_words`]), DIR is never configured, no driver entry,
    /// reported unavailable.
    pub unused: bool,
}

/// The RP2040 image's TMC2209 bus: a board `uart-bus` in mode
/// `"single-wire-resistor"` on a hardware UART.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rp2040DriverBus {
    /// Bus name (`"TMC-UART-BUS"`).
    pub name: String,
    /// UART block: 0 (`UART0`) or 1 (`UART1`).
    pub block: u8,
    /// TX pin (`GPIOn`).
    pub tx: u8,
    /// RX pin (`GPIOn`).
    pub rx: u8,
}

/// How the RP2040 image reaches its TMC2209s: one bus or one line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rp2040Drivers {
    /// A hardware UART (`uart-bus`).
    Uart(Rp2040DriverBus),
    /// A line of its own (`comm-pin`) on this pin (`GPIOn`), by PIO
    /// ([`crate::pio_line`]).
    Line(u8),
}

impl Rp2040Drivers {
    /// The pins it takes (bit n = `GPIOn`).
    pub fn pins(&self) -> u32 {
        match self {
            Self::Uart(b) => 1 << b.tx | 1 << b.rx,
            Self::Line(n) => 1 << n,
        }
    }

    fn what(&self) -> String {
        match self {
            Self::Uart(b) => format!("uart-bus `{}`", b.name),
            Self::Line(n) => format!("comm-pin GPIO{n}"),
        }
    }
}

/// The motor table of an RP2040 board: its steppers in board-file order
/// (the motor index the host uses), `unused` (the `unused-motors` names)
/// left as inert slots, and the driver bus or line of the soldered
/// TMC2209s. An
/// unused motor's driver is not looked at, so one this image cannot drive
/// does not refuse the build.
///
/// Refused, for the motors in use: a pin that is not `GPIO0`..`GPIO29`; a
/// driver other than a soldered TMC2209 on a `uart-bus` or on its own
/// `comm-pin` (sockets and SPI drivers: not built for the RP2040); a
/// `comm-pin` with `idle="driven"`; drivers on more than one bus or line; a
/// TMC2209 address above 3; two drivers at one address; a bus that is not
/// `"single-wire-resistor"` or whose pins are not that UART's TX and RX
/// (RP2040 datasheet 2.19.2, Table 280: [`crate::chip::rp2040_uart_pin`]);
/// an `unused` name that is no stepper; more than 8 steppers (the wire's
/// availability mask).
pub fn rp2040_motors(
    board: &kiseki_board::Board,
    unused: &[&str],
) -> Result<(Vec<Rp2040Motor>, Option<Rp2040Drivers>), String> {
    let pin = |name: &str, what: &str, s: &kiseki_board::model::Signal| {
        bank_pin(s.pin.as_str())
            .map(|n| (n, s.active_low))
            .ok_or_else(|| format!("stepper `{name}`: {what} {} is not GPIO0..GPIO29", s.pin))
    };
    let mut motors = Vec::new();
    let mut bus: Option<Rp2040Drivers> = None;
    for (r, s) in board.steppers() {
        let name = r.name.as_str();
        let is_unused = unused.contains(&name);
        let mut driver_address = None;
        // An unused motor's driver is not looked at: its slot is inert
        // whatever the board has there.
        if let Some(d) = s.driver.as_ref().filter(|_| !is_unused) {
            let (b, address) = match (&d.kind, &d.uart, &d.comm_pin, &d.spi) {
                (DriverKind::Tmc2209, Some(u), None, None) => (
                    rp2040_driver_bus(board, &u.bus)
                        .map(Rp2040Drivers::Uart)
                        .map_err(|e| format!("stepper `{name}`: {e}"))?,
                    u.address,
                ),
                (DriverKind::Tmc2209, None, Some(p), None) => {
                    let n = bank_pin(p.as_str()).ok_or_else(|| {
                        format!("stepper `{name}`: comm-pin {p} is not GPIO0..GPIO29")
                    })?;
                    if d.comm_idle == kiseki_board::model::LineIdle::Driven {
                        return Err(format!(
                            "stepper `{name}`: comm-pin {p}: `idle=\"driven\"` is not built for the RP2040 \
                             (its line rests on the pad's pull-up)"
                        ));
                    }
                    let a = d.comm_address.ok_or_else(|| {
                        format!("stepper `{name}`: comm-pin {p} without the TMC2209's address")
                    })?;
                    (Rp2040Drivers::Line(n), a)
                }
                _ => {
                    return Err(format!(
                        "stepper `{name}`: its driver is not a TMC2209 on a uart-bus or a comm-pin of its \
                         own; the RP2040 image drives only those (no sockets or SPI drivers)"
                    ));
                }
            };
            if let Some(old) = &bus
                && *old != b
            {
                return Err(format!(
                    "stepper `{name}`: drivers on two buses ({}, {}); one driver bus or line is supported",
                    old.what(),
                    b.what()
                ));
            }
            bus = Some(b);
            if address > 3 {
                return Err(format!(
                    "stepper `{name}`: TMC2209 address {address} above 3"
                ));
            }
            driver_address = Some(address);
        }
        motors.push(Rp2040Motor {
            name: name.to_string(),
            step: pin(name, "STEP", &s.step)?,
            dir: pin(name, "DIR", &s.dir)?,
            enable: pin(name, "ENABLE", &s.enable)?,
            driver_address,
            unused: is_unused,
        });
    }
    if motors.len() > 8 {
        return Err(format!(
            "{} steppers: the RP2040 image drives at most 8",
            motors.len()
        ));
    }
    for n in unused {
        if !motors.iter().any(|m| m.name == *n) {
            return Err(format!(
                "no stepper `{n}` to leave unused (steppers: {})",
                motors
                    .iter()
                    .map(|m| m.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    for (i, a) in motors.iter().enumerate() {
        if let Some(x) = a.driver_address
            && let Some(b) = motors
                .iter()
                .skip(i.saturating_add(1))
                .find(|b| b.driver_address == Some(x))
        {
            return Err(format!(
                "steppers `{}` and `{}`: both drivers at address {x}",
                a.name, b.name
            ));
        }
    }
    // A bus nobody uses (every driver's motor unused) is not opened.
    if motors.iter().all(|m| m.driver_address.is_none()) {
        bus = None;
    }
    Ok((motors, bus))
}

/// A board `uart-bus` as the RP2040 image's driver bus.
fn rp2040_driver_bus(board: &kiseki_board::Board, name: &str) -> Result<Rp2040DriverBus, String> {
    use crate::chip::{Rp2040UartPin, rp2040_uart_pin};
    let b = driver_uart_bus(board, name)?;
    let BusWiring::Resistor { tx, rx } = &b.wiring else {
        return Err(format!(
            "uart-bus `{name}`: the RP2040 image drives mode \"single-wire-resistor\" only"
        ));
    };
    let block = match b.periph.as_str() {
        "UART0" => 0u8,
        "UART1" => 1,
        p => return Err(format!("uart-bus `{name}`: {p} is not UART0 or UART1")),
    };
    let role = |p: &str, want: Rp2040UartPin, what: &str| {
        let n = bank_pin(p)
            .ok_or_else(|| format!("uart-bus `{name}`: {what} {p} is not GPIO0..GPIO29"))?;
        if rp2040_uart_pin(n) != Some((block, want)) {
            return Err(format!(
                "uart-bus `{name}`: {p} is not {} {what} (RP2040 datasheet 2.19.2, Table 280)",
                b.periph
            ));
        }
        Ok(n)
    };
    Ok(Rp2040DriverBus {
        name: name.to_string(),
        block,
        tx: role(tx, Rp2040UartPin::Tx, "TX")?,
        rx: role(rx, Rp2040UartPin::Rx, "RX")?,
    })
}

/// The pins the RP2040 analyser mirrors may use (user decision 5 of
/// 2026-12-16): GPIO0 and GPIO1 (the Pi header P5 of the SKR Pico) and
/// GPIO29 (its servo header). On another board, only those its file has on
/// a `header` ([`rp2040_header_pins`]).
pub const RP2040_MIRROR_PINS: [u8; 3] = [0, 1, 29];

/// Whether an RP2040 image's users of its two PIO blocks fit together. A
/// `burst` image's mirrors are SIO writes and take no state machine.
///
/// Without a CAN link the step output has PIO0 to itself, and on PIO1 0
/// is the LED chain's; a `precise-pio` image runs each of its `copies`
/// STEP and DIR mirrors on one from 1 up, and its bench image
/// (`bench-stream`) counts pulses with 3; a driver line (`line`: its
/// `GPIOn`) takes 3 ([`crate::pio_line::SM`]).
///
/// A CAN link (`can`) has PIO1 whole: no mirrors, no pulse counter, and
/// the driver line on PIO0 beside a `precise-pio` image's machines, one
/// for each of the board's `motors`.
pub fn rp2040_pio_check(
    can: bool,
    precise_pio: bool,
    bench: bool,
    motors: usize,
    copies: usize,
    line: Option<u8>,
) -> Result<(), String> {
    if !precise_pio {
        return Ok(());
    }
    if can {
        if bench {
            return Err(
                "`bench-stream` with step-output \"precise-pio\" and a CAN link: its pulse counter needs \
                 PIO1, which is the CAN controller; build the bench image with the USB link, or with \
                 step-output \"burst\""
                    .into(),
            );
        }
        if copies > 0 {
            return Err(format!(
                "step-mirror: {copies} STEP and DIR mirrors with step-output \"precise-pio\" and a CAN \
                 link: they need PIO1, which is the CAN controller; use the USB link, step-output \
                 \"burst\", or the motion-tick marker alone"
            ));
        }
        if let Some(n) = line.filter(|_| motors > crate::pio_line::SM) {
            return Err(format!(
                "step-output \"precise-pio\" with a CAN link: {motors} motors take every state machine of \
                 PIO0 and none is left for the driver line on GPIO{n}; use step-output \"burst\""
            ));
        }
        return Ok(());
    }
    if let Some(n) = line.filter(|_| bench) {
        return Err(format!(
            "`bench-stream` with step-output \"precise-pio\": its pulse counter and the driver line on \
             GPIO{n} both need PIO1 state machine {}; build the bench image with step-output \"burst\", \
             or, to measure the board's other motors, leave this one out (`unused-motors`)",
            crate::pio_line::SM
        ));
    }
    let free = if bench || line.is_some() { 2 } else { 3 };
    if copies > free {
        let why = line.map_or(String::new(), |n| {
            format!(" (the driver line on GPIO{n} has one)")
        });
        return Err(format!(
            "step-mirror: {copies} STEP and DIR mirrors with step-output \"precise-pio\": one PIO1 state \
             machine each, {free} free in this image{why}"
        ));
    }
    Ok(())
}

/// The analyser mirrors of an RP2040 burst image (`step-mirror`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rp2040Mirror {
    /// The motion-tick marker pin (toggled at every motion tick).
    pub marker: Option<u8>,
    /// (STEP pin, mirror pin): the mirror is set and cleared in the same
    /// SIO store as the STEP pin it follows.
    pub step_pairs: Vec<(u8, u8)>,
    /// Per motor: the DIR mirror pin, written in the same SIO store as the
    /// motor's DIR pin.
    pub dir: Vec<Option<u8>>,
}

impl Rp2040Mirror {
    /// Every mirror and marker pin as a mask.
    pub fn pins(&self) -> u32 {
        let mut w = self.marker.map_or(0, |n| 1u32 << n);
        for (_, m) in &self.step_pairs {
            w |= 1 << m;
        }
        for m in self.dir.iter().flatten() {
            w |= 1 << m;
        }
        w
    }
}

/// The pins an RP2040 board has on its headers (bit n = `GPIOn`).
pub fn rp2040_header_pins(board: &kiseki_board::Board) -> u32 {
    (0..30u32)
        .filter(|n| board.on_header(&format!("GPIO{n}")))
        .fold(0, |w, n| w | 1 << n)
}

/// The `step-mirror` value of an RP2040 image: `<marker>,<motor 0>,...`
/// as on the STM32 (`-` for none, `<step>`, `<step>/<dir>`, `-/<dir>`),
/// every pin one of [`RP2040_MIRROR_PINS`], not in `reserved` (bit n =
/// `GPIOn` used on the board: `Device::reserved_pins`) and in `headers`
/// ([`rp2040_header_pins`]: a pin on no header may be another chip's
/// output, as all three are on the Mellow Fly SHT36 V3), each once, on a
/// driven motor. The RP2040 has one bank, so there is no port rule.
pub fn rp2040_step_mirror(
    motors: &[Rp2040Motor],
    spec: &str,
    reserved: u32,
    headers: u32,
) -> Result<Rp2040Mirror, String> {
    let tokens: Vec<&str> = spec.split(',').map(str::trim).collect();
    if tokens.iter().any(|t| t.is_empty()) {
        return Err("expected <marker>,<motor 0>[,<motor 1>...]; an entry is empty".into());
    }
    let entries = tokens.len().saturating_sub(1);
    if entries > motors.len() {
        return Err(format!(
            "{entries} motor entries for {} motors",
            motors.len()
        ));
    }
    let mut seen: Vec<u8> = Vec::new();
    let mut parse = |t: &str| -> Result<Option<u8>, String> {
        if t == "-" {
            return Ok(None);
        }
        let n = bank_pin(t)
            .filter(|n| RP2040_MIRROR_PINS.contains(n))
            .ok_or_else(|| format!("`{t}`: an RP2040 mirror pin is GPIO0, GPIO1 or GPIO29"))?;
        if reserved & 1 << n != 0 {
            return Err(format!("`{t}` is used by the board"));
        }
        if headers & 1 << n == 0 {
            return Err(format!(
                "`{t}` is on no header of this board: a chip on the board may drive it"
            ));
        }
        if seen.contains(&n) {
            return Err(format!("`{t}` listed twice"));
        }
        seen.push(n);
        Ok(Some(n))
    };
    let mut out = Rp2040Mirror {
        marker: None,
        step_pairs: Vec::new(),
        dir: vec![None; motors.len()],
    };
    out.marker = parse(tokens.first().copied().unwrap_or("-"))?;
    for (i, (t, m)) in tokens.iter().skip(1).zip(motors).enumerate() {
        let (s, d) = match t.split_once('/') {
            Some((s, d)) => (s.trim(), d.trim()),
            None => (*t, "-"),
        };
        let (s, d) = (parse(s)?, parse(d)?);
        if (s.is_some() || d.is_some()) && m.unused {
            return Err(format!(
                "mirror of motor {i} ({}): the motor is unused in this image",
                m.name
            ));
        }
        if let Some(s) = s {
            out.step_pairs.push((m.step.0, s));
        }
        if let Some(slot) = out.dir.get_mut(i) {
            *slot = d;
        }
    }
    if out.pins() == 0 {
        return Err("no mirror pin and no marker".into());
    }
    Ok(out)
}

/// A heater or PWM output of an RP2040 image: its gate pin (`GPIOn`),
/// polarity and, for a PWM output on hardware PWM, its slice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rp2040Gate {
    /// Resource name (`"HE"`, `"FAN1"`).
    pub name: String,
    /// The pin.
    pub pin: u8,
    /// Active low.
    pub active_low: bool,
    /// Hardware PWM: (slice 0..=7, channel B) of the pin's PWM function
    /// (F4; RP2040 datasheet 2.19.2, Table 280: [`crate::chip::rp2040_pwm`]);
    /// `None`: software PWM through SIO, as every heater.
    pub hw: Option<(u8, bool)>,
}

/// One PWM slice an RP2040 image runs: its number, the set-up for the
/// board's `pwm-hz`, and which channels carry an output (their output
/// inverted for an active-low output, so compare 0 is the inactive level
/// at either polarity).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rp2040PwmSlice {
    /// Slice 0..=7.
    pub slice: u8,
    /// Divider and TOP.
    pub timing: crate::pwm::Rp2040Slice,
    /// Channel A drives an output, and whether it is inverted.
    pub a: Option<bool>,
    /// Channel B drives an output, and whether it is inverted.
    pub b: Option<bool>,
}

/// The heaters and PWM outputs of an RP2040 board, in board order (heater
/// `i` = `heaters[i]`, PWM output `j` = `pwm_outputs[j]`, the indices the
/// host uses), and the PWM slices the image starts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rp2040Power {
    /// Heaters: always software PWM through SIO (`hw` `None`).
    pub heaters: Vec<Rp2040Gate>,
    /// PWM outputs: hardware PWM where the board names the pin's slice
    /// channel (`pwm="PWM<s>_<A|B>"`) and `hardware_pwm` is on.
    pub pwm_outputs: Vec<Rp2040Gate>,
    /// The slices those outputs run on, in slice order.
    pub slices: Vec<Rp2040PwmSlice>,
}

/// The power outputs of an RP2040 board ([`Rp2040Power`]). `hardware_pwm`
/// false (`hardware-pwm "off"`) puts every PWM output on software PWM.
///
/// Refused: a pin that is not `GPIO0`..`GPIO29`; a `pwm=` that is not the
/// pin's own slice channel or is an STM32 timer channel; two outputs on one
/// channel; two frequencies on one slice (the board loader refuses these
/// too); a `pwm-hz` with no 8-bit divider at `sys_hz`
/// ([`crate::pwm::Rp2040Slice::for_hz`]); more than 4 PWM outputs (fw-core's
/// `MAX_PWM_OUTPUTS`) or 4 heaters (the wire's).
pub fn rp2040_power(
    board: &kiseki_board::Board,
    hardware_pwm: bool,
    sys_hz: u32,
) -> Result<Rp2040Power, String> {
    let mut out = Rp2040Power::default();
    // (slice, hz) of the slices in use.
    let mut freq: Vec<(u8, u32)> = Vec::new();
    for r in &board.resources {
        let (o, heater) = match &r.kind {
            ResourceKind::Heater(o) => (o, true),
            ResourceKind::PwmOutput(o) => (o, false),
            _ => continue,
        };
        let name = r.name.as_str();
        let pin = bank_pin(o.pin.as_str())
            .ok_or_else(|| format!("`{name}`: {} is not GPIO0..GPIO29", o.pin))?;
        let hw = match (&o.pwm, heater, hardware_pwm) {
            (Some(p), false, true) => {
                let (slice, b) = crate::chip::rp2040_pwm(pin)
                    .ok_or_else(|| format!("`{name}`: GPIO{pin} has no PWM function"))?;
                if !p.slice || p.timer != slice || (p.channel == 2) != b {
                    return Err(format!(
                        "pwm-output `{name}`: `pwm=\"{}\"` is not GPIO{pin}'s PWM channel PWM{slice}_{} \
                         (RP2040 datasheet 2.19.2, Table 280)",
                        p.name(),
                        if b { 'B' } else { 'A' }
                    ));
                }
                match freq.iter().find(|(s, _)| *s == slice) {
                    Some((_, hz)) if *hz != p.hz => {
                        return Err(format!(
                            "pwm-output `{name}`: {} Hz on PWM slice {slice}, which runs at {hz} Hz \
                             (one frequency per slice)",
                            p.hz
                        ));
                    }
                    Some(_) => {}
                    None => freq.push((slice, p.hz)),
                }
                Some((slice, b))
            }
            _ => None,
        };
        let g = Rp2040Gate {
            name: name.to_string(),
            pin,
            active_low: o.active_low,
            hw,
        };
        if heater {
            out.heaters.push(g);
        } else {
            out.pwm_outputs.push(g);
        }
    }
    if out.heaters.len() > 4 {
        return Err(format!("{} heaters: the wire carries 4", out.heaters.len()));
    }
    if out.pwm_outputs.len() > 4 {
        return Err(format!(
            "{} pwm-outputs: the firmware drives at most 4",
            out.pwm_outputs.len()
        ));
    }
    freq.sort_unstable();
    for (slice, hz) in freq {
        let timing = crate::pwm::Rp2040Slice::for_hz(sys_hz, hz).ok_or_else(|| {
            format!(
                "PWM slice {slice}: {hz} Hz has no 8-bit divider with at least {} counts at {sys_hz} Hz",
                crate::pwm::MIN_PERIOD
            )
        })?;
        let mut s = Rp2040PwmSlice {
            slice,
            timing,
            a: None,
            b: None,
        };
        for g in &out.pwm_outputs {
            let b = match g.hw {
                Some((n, b)) if n == slice => b,
                _ => continue,
            };
            let ch = if b { &mut s.b } else { &mut s.a };
            if ch.replace(g.active_low).is_some() {
                return Err(format!(
                    "`{}`: PWM{slice}_{} used twice",
                    g.name,
                    if b { 'B' } else { 'A' }
                ));
            }
        }
        out.slices.push(s);
    }
    Ok(out)
}

/// One digital input slot of an RP2040 image, in the device's input
/// table order (`Device::input_table`, the index the host uses).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rp2040Input {
    /// Board name (`"X-STOP"`, `"PROBE.2"`).
    pub name: String,
    /// The pin.
    pub pin: u8,
    /// `false`: the image drives the pin itself (a mirror pin, a safe
    /// output); the slot keeps its index and cannot be configured.
    pub available: bool,
    /// The board fits no pull on the line (`external-pull` "none", or
    /// silent on a header pin): the slot rests on the pad pull-down, the
    /// chip's reset state, until the host configures it and again once
    /// released. `false` for a slot with an external pull: no MCU pull
    /// at rest, never one against the board's.
    pub rest_pull_down: bool,
}

/// The input slots of an RP2040 device ([`Rp2040Input`]): every slot of
/// `Device::input_table` (board `input`s, then free header pins), at most
/// [`kiseki_board::MAX_INPUTS`]. `driven` (bit n = `GPIOn`): the
/// pins the image drives (mirror pins, the safe masks, motor pins); such a
/// slot is unavailable. Refused: a pin that is not `GPIO0`..`GPIO29`.
pub fn rp2040_inputs(
    device: &kiseki_board::Device<'_>,
    driven: u32,
) -> Result<Vec<Rp2040Input>, String> {
    device
        .input_table()
        .into_iter()
        .take(kiseki_board::MAX_INPUTS)
        .map(|s| {
            let pin = bank_pin(s.pin.as_str())
                .ok_or_else(|| format!("input `{}`: {} is not GPIO0..GPIO29", s.name, s.pin))?;
            Ok(Rp2040Input {
                available: driven & 1 << pin == 0,
                rest_pull_down: s.external_pull == Pull::None,
                name: s.name,
                pin,
            })
        })
        .collect()
}

/// The pins (bit n = `GPIOn`) of the available slots that rest on the
/// pad pull-down ([`Rp2040Input::rest_pull_down`]): `board::INPUT_REST_DOWN`.
pub fn rp2040_input_rest_down(inputs: &[Rp2040Input]) -> u32 {
    inputs
        .iter()
        .filter(|i| i.available && i.rest_pull_down)
        .fold(0, |w, i| w | 1 << i.pin)
}

/// Pins the panic handler forces to their safe level: (port, pin, high).
/// Driver enables and STEP inactive, heaters and PWM outputs inactive.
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
    // The LED data line rests low (a GPIO output under the timer's
    // alternate function; `neopixel_park` returns the pin to it).
    for n in &r.neopixels {
        add(&Sig {
            pin: n.pin.clone(),
            active_low: false,
        });
    }
    v
}

/// The pins every fault forces in every image, whatever the step output and
/// its edges: driver enables, heaters and PWM outputs, inactive. The images
/// check [`fault_levels`] against it at compile time.
pub fn release_levels(r: &Resources) -> Vec<(u8, u8, bool)> {
    let enables = r.motors.iter().map(|m| &m.enable);
    enables
        .chain(r.held.iter().map(|h| &h.sig))
        .filter_map(|s| port_pin(&s.pin).map(|(port, n)| (port, n, s.active_low)))
        .collect()
}

/// Pins a fault forces: [`safe_levels`], but with STEP on both edges
/// (`step-edges "both"`) without the STEP pins, where forcing a level could
/// be a step. The drivers are released all the same.
pub fn fault_levels(r: &Resources, both_edges: bool) -> Vec<(u8, u8, bool)> {
    let mut v = safe_levels(r);
    if both_edges {
        let step: Vec<_> = r
            .motors
            .iter()
            .filter_map(|m| port_pin(&m.step.pin))
            .collect();
        v.retain(|&(port, n, _)| !step.contains(&(port, n)));
    }
    v
}

/// Check a blink pin given by `status-pin` (boards without `led`):
/// a valid MCU pin not used on-board (heater, pwm-output, output, stepper, bus,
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
/// (`"IO.1"`, `"EXP1.3"`) to header signal pins that are not used on-board;
/// `status_pin` is the MCU pin of a build-time status LED
/// (`status-pin`, boards without `led`). Input slots on either keep
/// their index but are unavailable.
pub fn resources(
    device: &kiseki_board::Device<'_>,
    spare: &[&str],
    status_pin: Option<&str>,
) -> Result<Resources, String> {
    let board = device.board;
    let mut motors = Vec::new();
    let mut pins: Vec<OutPin> = Vec::new();
    let mut heaters = Vec::new();
    let mut outs = Vec::new();
    let mut hw_pwm = Vec::new();
    let mut neopixels = Vec::new();
    let mut adc = Vec::new();
    let mut hiz = Vec::new();
    let mut inputs = Vec::new();
    let mut driver_bus: Option<DriverBus> = None;
    let mut driver_spi: Option<DriverSpiBus> = None;
    for r in &board.resources {
        match &r.kind {
            ResourceKind::Stepper(s) => {
                let mut driver_address = None;
                let (mut spi_cs, mut socket_spi) = (None, false);
                if let Some(d) = &s.driver
                    && let Some(sp) = &d.spi
                    && matches!(d.kind, DriverKind::Tmc5160 | DriverKind::Socket)
                {
                    let bus = driver_spi_bus(board, &sp.bus)
                        .map_err(|e| format!("stepper `{}`: {e}", r.name))?;
                    if let Some(b) = &driver_spi
                        && *b != bus
                    {
                        return Err(format!(
                            "stepper `{}`: SPI drivers on two buses (`{}`, `{}`); one driver SPI bus is supported",
                            r.name, b.name, bus.name
                        ));
                    }
                    driver_spi = Some(bus);
                    match (&sp.cs, d.kind) {
                        (Some(cs), DriverKind::Tmc5160) => spi_cs = Some(cs.as_str().to_string()),
                        (None, DriverKind::Socket) if d.comm_pin.is_some() => socket_spi = true,
                        _ => {
                            return Err(format!(
                                "stepper `{}`: SPI driver without a chip select",
                                r.name
                            ));
                        }
                    }
                }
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
                    comm_pin: s
                        .driver
                        .as_ref()
                        // A socket's line, or a soldered TMC2209's own
                        // line: both run as a line (`docs/tmc2209.md`).
                        .filter(|d| matches!(d.kind, DriverKind::Socket | DriverKind::Tmc2209))
                        .and_then(|d| d.comm_pin.as_ref())
                        .map(|p| p.as_str().to_string()),
                    line_driven: s.driver.as_ref().is_some_and(|d| {
                        d.kind == DriverKind::Tmc2209
                            && d.comm_pin.is_some()
                            && d.comm_idle == kiseki_board::model::LineIdle::Driven
                    }),
                    spi_cs,
                    socket_spi,
                    unused: false,
                    driver: None,
                    comm_idle: kiseki_board::build_options::CommPinIdle::PullUp,
                });
            }
            // `led`s are the firmware's (status LED, build.rs); never
            // exposed.
            ResourceKind::Heater(o) | ResourceKind::PwmOutput(o) => {
                let p = OutPin {
                    name: r.name.clone(),
                    sig: Sig {
                        pin: o.pin.as_str().to_string(),
                        active_low: o.active_low,
                    },
                };
                if matches!(r.kind, ResourceKind::Heater(_)) {
                    heaters.push(p);
                } else {
                    let pwm = match &o.pwm {
                        None => None,
                        Some(h) => Some(PwmChannel {
                            timer: h.timer,
                            channel: h.channel,
                            af: kiseki_board::timers::resolve(
                                &board.mcu.chip,
                                o.pin.as_str(),
                                h.timer,
                                h.channel,
                            )
                            .map_err(|e| format!("pwm-output `{}`: {e}", r.name))?,
                            hz: h.hz,
                        }),
                    };
                    outs.push(p);
                    hw_pwm.push(pwm);
                }
            }
            ResourceKind::Neopixel {
                pin,
                timer: Some(t),
            } => neopixels.push(Neopixel {
                name: r.name.clone(),
                pin: pin.as_str().to_string(),
                timer: t.timer,
                channel: t.channel,
                n: t.n,
                af: kiseki_board::timers::resolve_output(
                    &board.mcu.chip,
                    pin.as_str(),
                    t.timer,
                    t.channel,
                    t.n,
                )
                .map_err(|e| format!("neopixel `{}`: {e}", r.name))?,
            }),
            ResourceKind::Thermistor(t) => adc.push((r.name.clone(), t.pin.as_str().to_string())),
            ResourceKind::Output(o) => hiz.push(OutPin {
                name: r.name.clone(),
                sig: Sig {
                    pin: o.pin.as_str().to_string(),
                    active_low: o.active_low,
                },
            }),
            _ => {}
        }
    }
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
    for slot in device
        .input_table()
        .into_iter()
        .take(kiseki_board::MAX_INPUTS)
    {
        let pin = slot.pin.as_str().to_string();
        inputs.push(InPin {
            available: !pins.iter().any(|p| p.sig.pin == pin) && status_pin != Some(pin.as_str()),
            name: slot.name,
            pin,
            external_pull: slot.external_pull,
        });
    }
    if motors.len() > 255 || pins.len() > 255 || inputs.len() > 255 {
        return Err("more than 255 motors or pins".into());
    }
    let n_heaters = heaters.len();
    let mut held = heaters;
    held.extend(outs);
    Ok(Resources {
        motors,
        pins,
        held,
        heaters: n_heaters,
        parked: 0,
        hw_pwm,
        neopixels,
        adc,
        rtd: None,
        hiz,
        inputs,
        driver_bus,
        driver_spi,
    })
}

/// The `spi-bus` named by an SPI driver.
fn driver_spi_bus(board: &kiseki_board::Board, name: &str) -> Result<DriverSpiBus, String> {
    let Some(BusKind::Spi {
        periph,
        sck,
        miso,
        mosi,
    }) = board.bus("spi-bus", name).map(|b| &b.kind)
    else {
        return Err(format!("no spi-bus `{name}`"));
    };
    Ok(DriverSpiBus {
        name: name.to_string(),
        periph: periph.clone(),
        sck: sck.as_str().to_string(),
        miso: miso.as_str().to_string(),
        mosi: mosi.as_str().to_string(),
    })
}

/// Thermal outputs and inputs fw-core can control: kiseki-proto
/// `MAX_WIRE_HEATERS` / `MAX_WIRE_ADC` and fw-core `MAX_PWM_OUTPUTS` (4 each).
pub const THERMAL_WIRE_MAX: usize = 4;

/// Thermal resources beyond what the wire carries ([`THERMAL_WIRE_MAX`]):
/// (heaters, PWM outputs, thermistors) past the first four of each, by name.
/// They are still held inactive from boot and forced in every safe-state
/// path; fw-core ignores indices from 4 on (`heater_count().min(4)`), so
/// they can never be switched. The build warns about them.
pub fn thermal_beyond_wire(r: &Resources) -> (Vec<&str>, Vec<&str>, Vec<&str>) {
    let outs = pwm_outputs(r);
    let heaters = r.held.get(..r.heaters).unwrap_or(&[]);
    fn skip(v: &[OutPin]) -> Vec<&str> {
        v.iter()
            .skip(THERMAL_WIRE_MAX)
            .map(|p| p.name.as_str())
            .collect()
    }
    (
        skip(heaters),
        skip(outs),
        r.adc
            .iter()
            .skip(THERMAL_WIRE_MAX)
            .map(|a| a.0.as_str())
            .collect(),
    )
}

/// The PWM outputs of this build (`held` without heaters and parked pins).
pub fn pwm_outputs(r: &Resources) -> &[OutPin] {
    let end = r.held.len().saturating_sub(r.parked);
    r.held.get(r.heaters..end).unwrap_or(&[])
}

/// How a timer's registers are driven (`kiseki-fw-stm32` `hal::pwm_timer!`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimerKind {
    /// 16-bit general purpose, 4 channels (TIM3, TIM4): no main output enable.
    Gp16,
    /// Advanced (TIM1, TIM8): main output enable (BDTR.MOE).
    Advanced,
    /// TIM15 (2 channels) and TIM16/TIM17 (1 channel) with complementary
    /// outputs: main output enable (BDTR.MOE), limited compare modes.
    Compact,
}

impl TimerKind {
    /// The kind of `TIMn`, `None` for a timer this firmware does not drive
    /// for PWM (32-bit TIM2/TIM5/TIM23/TIM24, basic timers, others).
    pub fn of(timer: u8) -> Option<(TimerKind, u8)> {
        match timer {
            3 | 4 => Some((TimerKind::Gp16, 4)),
            1 | 8 => Some((TimerKind::Advanced, 4)),
            15 => Some((TimerKind::Compact, 2)),
            16 | 17 => Some((TimerKind::Compact, 1)),
            _ => None,
        }
    }
}

/// Check the PWM outputs' hardware PWM for this firmware and drop what it does
/// not build: `software` (`hardware-pwm "off"`) turns every PWM output to
/// software PWM; a PWM output beyond the wire's four is never switched, so its
/// `pwm=` is dropped (returned as a warning). Errors: a timer in
/// `reserved` (timer, what uses it), a timer this firmware cannot drive,
/// a channel the timer does not have, a channel used twice, one timer at
/// two frequencies.
pub fn hw_pwm(
    r: &mut Resources,
    reserved: &[(u8, &str)],
    software: bool,
) -> Result<Vec<String>, String> {
    let mut warn = Vec::new();
    let names: Vec<String> = pwm_outputs(r).iter().map(|p| p.name.clone()).collect();
    let mut seen: Vec<(u8, u8, u32, &str)> = Vec::new();
    for (i, slot) in r.hw_pwm.iter_mut().enumerate() {
        let name = names.get(i).map_or("?", String::as_str);
        let Some(p) = *slot else { continue };
        if software {
            *slot = None;
            continue;
        }
        if i >= THERMAL_WIRE_MAX {
            warn.push(format!(
                "pwm-output `{name}`: beyond the wire's {THERMAL_WIRE_MAX} PWM outputs (never switched): its `pwm=` is ignored"
            ));
            *slot = None;
            continue;
        }
        if let Some((_, what)) = reserved.iter().find(|(t, _)| *t == p.timer) {
            return Err(format!(
                "pwm-output `{name}`: TIM{}_CH{}: TIM{} is this firmware's {what}; choose another channel of the pin or leave `pwm=` out (software PWM)",
                p.timer, p.channel, p.timer
            ));
        }
        let Some((_, chans)) = TimerKind::of(p.timer) else {
            return Err(format!(
                "pwm-output `{name}`: TIM{}: not a timer this firmware drives for PWM (16-bit TIM1, TIM3, TIM4, TIM8, TIM15, TIM16, TIM17); leave `pwm=` out (software PWM)",
                p.timer
            ));
        };
        if p.channel == 0 || p.channel > chans {
            return Err(format!(
                "pwm-output `{name}`: TIM{} has no channel {}",
                p.timer, p.channel
            ));
        }
        for (t, c, hz, other) in &seen {
            if *t == p.timer && *c == p.channel {
                return Err(format!(
                    "pwm-output `{name}`: TIM{}_CH{} is already the PWM channel of pwm-output `{other}`",
                    p.timer, p.channel
                ));
            }
            if *t == p.timer && *hz != p.hz {
                return Err(format!(
                    "pwm-output `{name}`: {} Hz on TIM{}, which pwm-output `{other}` runs at {hz} Hz (one frequency per timer)",
                    p.hz, p.timer
                ));
            }
        }
        seen.push((p.timer, p.channel, p.hz, name));
    }
    Ok(warn)
}

/// Every pin this build or the board's motors use (STEP, DIR, ENABLE,
/// comm lines, the driver bus, output, held, hi-Z and ADC pins) plus
/// `taken`: the pins a bench option must not claim.
fn used_pins(r: &Resources, taken: &[&str]) -> Vec<String> {
    let mut used: Vec<String> = Vec::new();
    for m in &r.motors {
        used.extend([m.step.pin.clone(), m.dir.pin.clone(), m.enable.pin.clone()]);
        used.extend(m.comm_pin.clone());
    }
    for p in r.pins.iter().chain(&r.held).chain(&r.hiz) {
        used.push(p.sig.pin.clone());
    }
    used.extend(r.adc.iter().map(|a| a.1.clone()));
    if let Some(b) = &r.rtd {
        used.extend(rtd_pins(b).map(str::to_string));
    }
    used.extend(r.neopixels.iter().map(|n| n.pin.clone()));
    // The shared driver bus (TMC UART), whether or not the board file
    // reserves its pins.
    if let Some(b) = &r.driver_bus {
        match &b.wiring {
            BusWiring::Resistor { tx, rx } => used.extend([tx.clone(), rx.clone()]),
            BusWiring::HalfDuplexTx(p) | BusWiring::HalfDuplexRx(p) => used.push(p.clone()),
        }
    }
    used.extend(taken.iter().map(|t| (*t).to_string()));
    used
}

/// Every pin of the RTD converters' bus.
fn rtd_pins(b: &RtdBus) -> impl Iterator<Item = &str> {
    b.pins.iter().map(String::as_str).chain(b.chip_selects())
}

/// The RTD converters of this build (`rtd-bus`, `rtd`, `thermistors`;
/// `kiseki_board::rtd`, docs/thermal.md "RTD converters"): takes their pins
/// (input slots on them become unavailable), leaves in [`Resources::adc`]
/// the thermistors the options name, and puts the line of a socket on the
/// wires, its SPI module's chip select, high. Call after [`park_motors`] and
/// before anything that takes a free pin. `taken`: pins of this build that
/// `r` does not hold (the status LED's).
pub fn rtd_bus(
    board: &kiseki_board::Board,
    r: &mut Resources,
    opts: &kiseki_board::build_options::BuildOptions,
    family: crate::chip::Family,
    taken: &[&str],
) -> Result<(), String> {
    use kiseki_board::build_options::{CommPinIdle, OptionKey};
    let Some(b) = kiseki_board::rtd::from_options(board, opts)? else {
        return Ok(());
    };
    if family == crate::chip::Family::F1 {
        let pins: Vec<String> = rtd_pins(&b).map(str::to_string).collect();
        f1_swd_bus_pins("rtd", &pins)?;
    }
    let ports = family.ports();
    let i2c = bus_option_pins(board, "i2c-bus", opts.get(OptionKey::I2cBus))?;
    let lines: Vec<&str> = r
        .motors
        .iter()
        .filter_map(|m| m.comm_pin.as_deref())
        .collect();
    let used = used_pins(r, taken);
    for p in rtd_pins(&b) {
        if !port_pin(p).is_some_and(|(port, _)| ports.contains(&port)) {
            return Err(format!("rtd: {p} is not a GPIO port pin of this build"));
        }
        // A thermistor's pin is refused by the board's rules, read or not;
        // the lines of the sockets on the wires are the bus's here.
        if i2c.iter().any(|u| u == p) || used.iter().any(|u| u == p) && !lines.contains(&p) {
            return Err(format!(
                "rtd: {p} is also used by another part of this build"
            ));
        }
    }
    for i in r.inputs.iter_mut() {
        if rtd_pins(&b).any(|p| p == i.pin) {
            i.available = false;
        }
    }
    for m in r.motors.iter_mut() {
        if m.comm_pin
            .as_deref()
            .is_some_and(|p| b.chip_selects().any(|c| c == p))
        {
            m.comm_idle = CommPinIdle::High;
        }
    }
    r.adc.retain(|a| b.channels.thermistors().contains(&a.0));
    r.rtd = Some(b);
    Ok(())
}

/// `board.rs` source both firmware crates share for the converters: how
/// each is wired, and the channel count of the thermal report.
pub fn rtd_render(rtd: Option<&RtdBus>, adc: usize) -> String {
    let chips: &[kiseki_board::rtd::RtdChip] = rtd.map_or(&[], |b| &b.chips);
    let mut s = format!(
        "/// Channels of the thermal report: the ADC's, then the RTD converters'.\npub const CHANNEL_COUNT: usize = {};\n",
        adc.saturating_add(chips.len())
    );
    if chips.is_empty() {
        return s;
    }
    let cfg: Vec<String> = chips
        .iter()
        .map(|c| {
            format!(
                "kiseki_fw_support::max31865::ChipConfig {{ three_wire: {}, hz_50: {} }}",
                c.wires == 3,
                c.mains_hz == 50
            )
        })
        .collect();
    let names: Vec<String> = chips.iter().map(|c| format!("{:?}", c.name)).collect();
    let _ = writeln!(
        s,
        "/// The RTD converters, in channel order.\npub const RTD: [kiseki_fw_support::max31865::ChipConfig; {n}] = [{}];\n\
         /// Their names (for logs).\n#[allow(dead_code)]\npub const RTD_NAMES: [&str; {n}] = [{}];",
        cfg.join(", "),
        names.join(", "),
        n = chips.len(),
    );
    s
}

/// `board.rs` source for the converters' pins on an STM32: `RTD_CS_EARLY`
/// (the chip selects of every chip on the wires, driven high by the boot's
/// first step) and `rtd_pins!` ((SCK, MOSI, MISO, their chip selects, the
/// other chips')). The lines of sockets are `idle_comm_pins!`'s.
pub fn rtd_pins_render(r: &Resources) -> String {
    let pin = |p: &str| format!("crate::drivers::cs($p.{p})");
    let early: Vec<String> = r
        .rtd
        .iter()
        .flat_map(|b| b.chip_selects())
        .filter_map(port_pin)
        .map(|(port, n)| format!("({port}, {n})"))
        .collect();
    let mut s = format!(
        "/// Chip selects on the RTD converters' bus, high from early boot: (port, pin).\npub const RTD_CS_EARLY: [(u8, u8); {}] = [{}];\n",
        early.len(),
        early.join(", ")
    );
    if let Some(b) = &r.rtd {
        let line = |p: &str| r.motors.iter().any(|m| m.comm_pin.as_deref() == Some(p));
        let own: Vec<String> = b.chips.iter().map(|c| pin(&c.cs)).collect();
        let idle = b
            .idle_cs
            .iter()
            .map(|(_, p)| p.as_str())
            .filter(|p| !line(p));
        let idle: Vec<String> = idle.map(pin).collect();
        let [sck, miso, mosi] = &b.pins;
        let _ = writeln!(
            s,
            "/// The RTD converters' pins: SCK, MOSI, MISO, their chip selects, the other chips' chip selects.\nmacro_rules! rtd_pins {{ ($p:ident) => {{ ({}, {}, embassy_stm32::gpio::Input::new($p.{miso}, embassy_stm32::gpio::Pull::Up), [{}], {{ let idle: [embassy_stm32::gpio::Output<'static>; {}] = [{}]; idle }}) }}; }}\npub(crate) use rtd_pins;",
            pin(sck),
            pin(mosi),
            own.join(", "),
            idle.len(),
            idle.join(", "),
        );
    }
    s
}

/// The bit-banged SPI buses of an RP2040 image: the RTD converters', the
/// accelerometer's, or one for both.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rp2040Spi {
    /// The converters' bus.
    pub rtd: Option<RtdBus>,
    /// The accelerometer.
    pub accel: Option<AccelBus>,
    /// SCK, MISO and MOSI (bit n = `GPIOn`).
    pub bus_mask: u32,
    /// Every chip select on the wires (bit n = `GPIOn`), of the chips the
    /// image reads and of the others: high from the boot code on, in no safe
    /// level (a forced one would break a transfer).
    pub cs_mask: u32,
}

/// The SPI buses of an RP2040 image ([`rtd_bus`]'s and
/// [`spi_bus_accelerometer`]'s rules; no bus that nothing reads). `safe`:
/// the image's safe levels.
pub fn rp2040_spi(
    board: &kiseki_board::Board,
    opts: &kiseki_board::build_options::BuildOptions,
    safe: SafeWords,
) -> Result<Rp2040Spi, String> {
    use kiseki_board::build_options::OptionKey;
    let rtd = kiseki_board::rtd::from_options(board, opts).map_err(|e| format!("`rtd`: {e}"))?;
    let set = |k| {
        opts.get(k)
            .map(str::trim)
            .filter(|v| !v.is_empty() && *v != "off")
    };
    let spi = set(OptionKey::SpiBus);
    let shared = rtd.as_ref().is_some_and(|b| b.accelerometer.is_some());
    let accel = match set(OptionKey::Accelerometer) {
        None => None,
        Some(a) => {
            if !shared {
                accelerometer_bus_declared(board, a, spi)?;
            }
            Some(accelerometer_bus(board, a, None, shared)?)
        }
    };
    if let Some(s) = spi
        && (accel.is_none() || shared)
    {
        return Err(format!(
            "`spi-bus` {s}: the RP2040 image has no SPI bus but one an accelerometer or an rtd is read on"
        ));
    }
    let bits = |pins: Vec<&str>| {
        pins.into_iter().try_fold(0u32, |w, p| {
            let n = bank_pin(p).ok_or_else(|| format!("SPI pin {p} is not GPIO0..GPIO29"))?;
            Ok::<_, String>(w | 1 << n)
        })
    };
    let (mut wires, mut selects) = (Vec::new(), Vec::new());
    if let Some(b) = &rtd {
        wires.extend(b.pins.iter().map(String::as_str));
        selects.extend(b.chip_selects());
    }
    if let Some(a) = &accel {
        wires.extend([a.sck.as_str(), &a.miso, &a.mosi]);
        selects.push(&a.cs);
        selects.extend(a.idle.iter().map(String::as_str));
    }
    let i2c = bus_option_pins(board, "i2c-bus", opts.get(OptionKey::I2cBus))?;
    let mirror = opts.get(OptionKey::StepMirror).unwrap_or_default();
    let mirror: Vec<&str> = mirror.split([',', '/']).map(str::trim).collect();
    for p in wires.iter().chain(&selects) {
        let forced = (safe.high | safe.low) & bits(vec![p])? != 0;
        if forced || i2c.iter().any(|u| u == p) || mirror.contains(p) {
            return Err(format!(
                "SPI pin {p} is also used by another part of this build"
            ));
        }
    }
    let (bus_mask, cs_mask) = (bits(wires)?, bits(selects)?);
    if bus_mask & cs_mask != 0 {
        return Err("a chip select is also a wire of an SPI bus".into());
    }
    Ok(Rp2040Spi {
        bus_mask,
        cs_mask,
        rtd,
        accel,
    })
}

/// `rtd_pins!` of an RP2040 image: the converters' SCK, MOSI, MISO, their
/// chip selects, and those of the chips the image does not read. Empty
/// without a converter.
pub fn rp2040_rtd_pins_render(rtd: Option<&RtdBus>) -> String {
    let Some(b) = rtd else {
        return String::new();
    };
    let out = |p: &str| gpio_out(None, p, true);
    let [sck, miso, mosi] = &b.pins;
    let own: Vec<String> = b.chips.iter().map(|c| out(&c.cs)).collect();
    let idle: Vec<String> = b.idle_cs.iter().map(|(_, p)| out(p)).collect();
    format!(
        "/// The RTD converters' pins: SCK, MOSI, MISO, their chip selects, those of the chips not read.\nmacro_rules! rtd_pins {{ ($p:ident) => {{ ({}, {}, {}, [{}], {{ let idle: [embassy_rp::gpio::Output<'static>; {}] = [{}]; idle }}) }}; }}\npub(crate) use rtd_pins;\n",
        out(sck),
        out(mosi),
        gpio_in(None, miso),
        own.join(", "),
        idle.len(),
        idle.join(", "),
    )
}

/// Source that opens board pin `p` as a push-pull output at `high`.
/// `family`: an STM32's; `None`: the RP2040.
fn gpio_out(family: Option<crate::chip::Family>, p: &str, high: bool) -> String {
    let level = if high { "High" } else { "Low" };
    match family {
        Some(_) => format!(
            "embassy_stm32::gpio::Output::new($p.{p}, embassy_stm32::gpio::Level::{level}, embassy_stm32::gpio::Speed::Medium)"
        ),
        None => format!(
            "embassy_rp::gpio::Output::new($p.PIN_{}, embassy_rp::gpio::Level::{level})",
            p.trim_start_matches("GPIO")
        ),
    }
}

/// Source that opens board pin `p` as an input with pull-up.
fn gpio_in(family: Option<crate::chip::Family>, p: &str) -> String {
    match family {
        Some(_) => {
            format!("embassy_stm32::gpio::Input::new($p.{p}, embassy_stm32::gpio::Pull::Up)")
        }
        None => format!(
            "embassy_rp::gpio::Input::new($p.PIN_{}, embassy_rp::gpio::Pull::Up)",
            p.trim_start_matches("GPIO")
        ),
    }
}

/// Boot-stage marker for the bench (`--set boot-marker=<pin>`, test
/// images only): one free pin (as for test PWM outputs), its input slot made
/// unavailable; returns `board.rs` code with `BOOT_MARKER: (port, pin)`.
/// The firmware raises and lowers it at named boot stages
/// (`hal::boot_marker`, `main.rs`), so an analyser shows where in the
/// boot another pin changes.
pub fn boot_marker(
    device: &kiseki_board::Device<'_>,
    r: &mut Resources,
    spec: &str,
    taken: &[&str],
) -> Result<String, String> {
    let name = spec.trim();
    let pin = Pin::parse(name).ok_or_else(|| format!("`{name}` is not an MCU pin"))?;
    if device.reserved_pins.contains(&pin) || used_pins(r, taken).iter().any(|u| u == pin.as_str())
    {
        return Err(format!("`{name}` is used by the board or this build"));
    }
    let (port, n) =
        port_pin(pin.as_str()).ok_or_else(|| format!("`{name}` is not a GPIO port pin"))?;
    for i in r.inputs.iter_mut() {
        if i.pin == pin.as_str() {
            i.available = false;
        }
    }
    Ok(format!(
        "/// Boot-stage marker pin (`boot-marker`): (port, pin).\npub const BOOT_MARKER: (u8, u8) = ({port}, {n});\n"
    ))
}

/// Test PWM outputs for the bench (`--set test-pwm-outputs=<pin>[:TIMx_CHy[:hz]],...`,
/// at most four): the listed free pins become this build's PWM outputs, in
/// order, each with hardware PWM on the named channel or software PWM
/// without one; the board's own PWM outputs stay held inactive (parked) and can
/// never be switched. Every pin must be free (not used on-board or by
/// this build, not in `taken`), listed once; its input slot becomes
/// unavailable. Active high.
pub fn test_pwm_outputs(
    device: &kiseki_board::Device<'_>,
    r: &mut Resources,
    spec: &str,
    taken: &[&str],
) -> Result<(), String> {
    let items: Vec<&str> = spec
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if items.is_empty() || items.len() > THERMAL_WIRE_MAX {
        return Err(format!(
            "expected 1 to {THERMAL_WIRE_MAX} entries `<pin>[:TIMx_CHy[:hz]]`"
        ));
    }
    let used = used_pins(r, taken);
    let mut out = Vec::new();
    let mut pwm = Vec::new();
    for it in &items {
        let mut parts = it.split(':');
        let name = parts.next().unwrap_or("");
        let pin = Pin::parse(name).ok_or_else(|| format!("`{name}` is not an MCU pin"))?;
        if device.reserved_pins.contains(&pin) || used.iter().any(|u| u == pin.as_str()) {
            return Err(format!("`{name}` is used by the board or this build"));
        }
        if out.iter().any(|p: &OutPin| p.sig.pin == pin.as_str()) {
            return Err(format!("`{name}` listed twice"));
        }
        let ch = match parts.next() {
            None => None,
            Some(c) => {
                let (timer, channel) = kiseki_board::timers::parse_channel(c)
                    .ok_or_else(|| format!("`{c}` is not a timer channel (`TIMx_CHy`)"))?;
                let af = kiseki_board::timers::resolve(
                    &device.board.mcu.chip,
                    pin.as_str(),
                    timer,
                    channel,
                )?;
                let hz = match parts.next() {
                    None => kiseki_board::model::HwPwm::DEFAULT_HZ,
                    Some(h) => {
                        let v: u32 = h
                            .parse()
                            .map_err(|_| format!("`{h}` is not a frequency in Hz"))?;
                        if !kiseki_board::model::HwPwm::HZ_RANGE.contains(&v) {
                            return Err(format!("{v} Hz is outside 10..=50000"));
                        }
                        v
                    }
                };
                Some(PwmChannel {
                    timer,
                    channel,
                    af,
                    hz,
                })
            }
        };
        if parts.next().is_some() {
            return Err(format!("`{it}`: expected `<pin>[:TIMx_CHy[:hz]]`"));
        }
        out.push(OutPin {
            name: format!("TEST-{}", pin.as_str()),
            sig: Sig {
                pin: pin.as_str().to_string(),
                active_low: false,
            },
        });
        pwm.push(ch);
    }
    for i in r.inputs.iter_mut() {
        if out.iter().any(|p| p.sig.pin == i.pin) {
            i.available = false;
        }
    }
    // held = heaters, test PWM outputs, then the board's PWM outputs (parked).
    let board_outs: Vec<OutPin> = r.held.split_off(r.heaters);
    r.parked = board_outs.len();
    r.held.extend(out);
    r.held.extend(board_outs);
    r.hw_pwm = pwm;
    Ok(())
}

/// `board.rs` code for the PWM outputs' hardware PWM: `HW_PWM` (per PWM output:
/// (timer, channel, AF, Hz) or `None`), `hw_pwm_init!` (sets every
/// hardware-PWM timer up at 0 % and moves its pins to the timer; the PWM outputs'
/// periods in counts, 0 = software), `hw_pwm_write` (one CCR store) and
/// `hw_pwm_safe` (every hardware-PWM compare to 0 and an update event:
/// the output inactive at once; register writes, any context) and
/// `hw_pwm_park` (every hardware-PWM output pin back to a GPIO output at
/// the inactive level written by the safe levels; terminal paths).
pub fn hw_pwm_render(r: &Resources) -> String {
    let mut s = String::new();
    let outs = pwm_outputs(r);
    let n = outs.len();
    let rows: Vec<String> = (0..n)
        .map(|i| match r.hw_pwm.get(i).copied().flatten() {
            Some(p) => format!("Some(({}, {}, {}, {}))", p.timer, p.channel, p.af, p.hz),
            None => "None".into(),
        })
        .collect();
    let _ = writeln!(
        s,
        "/// Per PWM output: hardware PWM (timer, channel 1..=4, alternate function, Hz), `None`: software PWM.
         #[allow(dead_code)]
pub const HW_PWM: [Option<(u8, u8, u8, u32)>; {n}] = [{}];",
        rows.join(", ")
    );
    // Group by timer, in first-use order.
    let mut timers: Vec<u8> = Vec::new();
    for p in r.hw_pwm.iter().take(n).flatten() {
        if !timers.contains(&p.timer) {
            timers.push(p.timer);
        }
    }
    let mut init = String::new();
    let mut write = String::new();
    let mut safe = String::new();
    let mut park = String::new();
    for t in &timers {
        let Some((kind, _)) = TimerKind::of(*t) else {
            continue;
        };
        // Register layouts (stm32-metapac timer_v3): TIM15's one CCMR
        // holds both channels (`ccmr_output()`, mode type `Ocm`); the
        // others index CCMR by channel pair.
        let (ocm, moe, ccmr) = match kind {
            TimerKind::Gp16 => ("OcmGp", false, "pair"),
            TimerKind::Advanced => ("OcmGp", true, "pair"),
            TimerKind::Compact if *t == 15 => ("Ocm", true, "single"),
            TimerKind::Compact => ("OcmLimited", true, "pair"),
        };
        let mut chans = Vec::new();
        let mut hz = 0;
        for (i, (f, p)) in outs.iter().zip(&r.hw_pwm).enumerate() {
            let Some(p) = p.filter(|p| p.timer == *t) else {
                continue;
            };
            hz = p.hz;
            let Some((port, pin)) = port_pin(&f.sig.pin) else {
                continue;
            };
            let c = p.channel.saturating_sub(1);
            chans.push(format!(
                "({i}, {c}, {}, {port}, {pin}, {})",
                f.sig.active_low, p.af
            ));
            let _ = write!(
                write,
                "{i} => embassy_stm32::pac::TIM{t}.ccr({c}).write(|w| w.set_ccr(ccr)), "
            );
            let _ = write!(
                safe,
                "embassy_stm32::pac::TIM{t}.ccr({c}).write(|w| w.set_ccr(0)); "
            );
            let _ = write!(park, "crate::hal::pin_to_output({port}, {pin}); ");
        }
        let _ = write!(
            safe,
            "embassy_stm32::pac::TIM{t}.egr().write(|w| w.set_ug(true)); "
        );
        let _ = write!(
            init,
            "crate::hal::pwm_timer!({t}, embassy_stm32::pac::TIM{t}, $p.TIM{t}, embassy_stm32::pac::timer::vals::{ocm}::PWM_MODE1, {moe}, {ccmr}, {hz}, [{}], period); ",
            chans.join(", ")
        );
    }
    let _ = writeln!(
        s,
        "/// Sets up every hardware-PWM timer (compare 0: inactive) and moves its pins to the timer; per PWM output the period in counts (0: software PWM).
         macro_rules! hw_pwm_init {{ ($p:ident) => {{{{ #[allow(unused_mut)] let mut period = [0u32; {n}]; {init}period }}}}; }}
#[allow(unused_imports)]
pub(crate) use hw_pwm_init;
         /// One compare store for hardware-PWM output `output` (nothing for a software-PWM output).
         #[allow(dead_code, clippy::match_single_binding, clippy::single_match)]
#[inline(always)]
pub fn hw_pwm_write(output: u8, ccr: u16) {{ let _ = ccr; match output {{ {write}_ => {{}} }} }}
         /// Every hardware-PWM output inactive at once (compare 0 and an update event); register writes only, any context.
         #[inline(always)]
pub fn hw_pwm_safe() {{ {safe}}}
         /// Every hardware-PWM output pin back to a plain GPIO output (its output data already holds the inactive level): terminal paths only (panic, HardFault, bootloader entry), so the level no longer depends on the timer's configuration.
         #[inline(always)]
pub fn hw_pwm_park() {{ {park}}}"
    );
    s
}

/// DMAMUX request input of `TIMn_UP` on the STM32G0B1 (RM0444 Rev 6,
/// Table 55 "DMAMUX: assignment of multiplexer inputs to resources",
/// p. 298), for the timers the LED driver supports.
pub fn stm32g0_tim_up_request(timer: u8) -> Option<u8> {
    match timer {
        1 => Some(25),
        16 => Some(46),
        17 => Some(49),
        _ => None,
    }
}

/// Check the addressable LED data lines for this firmware and keep the
/// one it drives (the first of `r.neopixels`; the others only rest low). `g0`: the
/// chip family has the driver (STM32G0: timer update event to DMA);
/// `off` (`neopixel "off"`) drops them. Returns warnings. Errors: a
/// timer in `reserved`, a timer the driver cannot use (it needs TIM1,
/// TIM16 or TIM17: a main-output-enable timer with an update DMA
/// request), a channel the timer does not have, a timer a hardware-PWM
/// PWM output runs on (the LED waveform needs the whole timer: its period is
/// one bit).
pub fn neopixel(
    r: &mut Resources,
    reserved: &[(u8, &str)],
    g0: bool,
    off: bool,
) -> Result<Vec<String>, String> {
    let mut warn = Vec::new();
    if off {
        r.neopixels.clear();
        return Ok(warn);
    }
    if !g0 {
        if let Some(n) = r.neopixels.first() {
            warn.push(format!(
                "neopixel `{}`: addressable LEDs are not built for this chip family yet (the pin stays low)",
                n.name
            ));
        }
        // The pins still rest low (safe levels) but nothing drives them.
        return Ok(warn);
    }
    for extra in r.neopixels.iter().skip(1) {
        warn.push(format!(
            "neopixel `{}`: this firmware drives one chain per device (`{}`); the pin stays low",
            extra.name,
            r.neopixels.first().map_or("", |n| n.name.as_str())
        ));
    }
    let Some(n) = r.neopixels.first() else {
        return Ok(warn);
    };
    let out = kiseki_board::timers::TimerChannel {
        timer: n.timer,
        channel: n.channel,
        af: n.af,
        n: n.n,
    }
    .name();
    if let Some((_, what)) = reserved.iter().find(|(t, _)| *t == n.timer) {
        return Err(format!(
            "neopixel `{}`: {out}: TIM{} is this firmware's {what}; choose another timer output of the pin, or build without the chain (neopixel \"off\")",
            n.name, n.timer
        ));
    }
    let chans = match (TimerKind::of(n.timer), stm32g0_tim_up_request(n.timer)) {
        (Some((TimerKind::Advanced | TimerKind::Compact, c)), Some(_)) => c,
        _ => {
            return Err(format!(
                "neopixel `{}`: {out}: the LED driver needs TIM1, TIM16 or TIM17 (main output enable, update DMA request); build without the chain with neopixel \"off\"",
                n.name
            ));
        }
    };
    if n.channel == 0 || n.channel > chans {
        return Err(format!(
            "neopixel `{}`: TIM{} has no channel {}",
            n.name, n.timer, n.channel
        ));
    }
    let out_names: Vec<String> = pwm_outputs(r).iter().map(|p| p.name.clone()).collect();
    if let Some((i, _)) = r
        .hw_pwm
        .iter()
        .enumerate()
        .find(|(_, p)| p.is_some_and(|p| p.timer == n.timer))
    {
        return Err(format!(
            "neopixel `{}`: {out}: TIM{} is the hardware PWM timer of pwm-output `{}` (the LED waveform needs the whole timer); build that output on software PWM (hardware-pwm \"off\") or without the chain (neopixel \"off\")",
            n.name,
            n.timer,
            out_names.get(i).map_or("?", String::as_str)
        ));
    }
    Ok(warn)
}

/// A test chain for the bench (`--set test-neopixel=<pin>`:TIMx_CHy[N]`):
/// the LED data line of this build is the named free pin (not used
/// on-board or by this build, not in `taken`) instead of the board's
/// `neopixel`, whose pin then only rests low. The pin's input slot becomes
/// unavailable.
pub fn test_neopixel(
    device: &kiseki_board::Device<'_>,
    r: &mut Resources,
    spec: &str,
    taken: &[&str],
) -> Result<(), String> {
    let (name, out) = spec
        .trim()
        .split_once(':')
        .ok_or("expected `<pin>:TIMx_CHy` (e.g. `PB9:TIM17_CH1`)")?;
    let pin = Pin::parse(name).ok_or_else(|| format!("`{name}` is not an MCU pin"))?;
    let used = used_pins(r, taken);
    if device.reserved_pins.contains(&pin) || used.iter().any(|u| u == pin.as_str()) {
        return Err(format!("`{name}` is used by the board or this build"));
    }
    let (timer, channel, n) = kiseki_board::timers::parse_output(out)
        .ok_or_else(|| format!("`{out}` is not a timer output (`TIMx_CHy` or `TIMx_CHyN`)"))?;
    let af = kiseki_board::timers::resolve_output(
        &device.board.mcu.chip,
        pin.as_str(),
        timer,
        channel,
        n,
    )?;
    for i in r.inputs.iter_mut() {
        if i.pin == pin.as_str() {
            i.available = false;
        }
    }
    // First: the chain this build drives; the board's own pins follow
    // and stay low.
    r.neopixels.insert(
        0,
        Neopixel {
            name: format!("TEST-{}", pin.as_str()),
            pin: pin.as_str().to_string(),
            timer,
            channel,
            n,
            af,
        },
    );
    Ok(())
}

/// `board.rs` code for the addressable LED chain (after [`neopixel`]):
/// `NEOPIXEL` (timer, channel, complementary, pin, AF, or `None`),
/// `neopixel_init!` (sets the timer up with the line low and moves the
/// pin to it; the bit timing, `None` without a chain or when the timer
/// clock cannot make the waveform) and `neopixel_park` (the pin back to
/// a GPIO output, whose data is low: terminal paths). `driven` is false
/// on a chip family without the driver.
pub fn neopixel_render(r: &Resources, driven: bool) -> String {
    let mut s = String::new();
    let chain = r.neopixels.first().filter(|_| driven);
    let row = chain.map_or("None".to_string(), |n| {
        format!(
            "Some(({}, {}, {}, {:?}, {}))",
            n.timer, n.channel, n.n, n.pin, n.af
        )
    });
    let _ = writeln!(
        s,
        "/// The addressable LED data line: (timer, channel 1..=4, complementary output, pin, alternate function), `None`: no chain.
         #[allow(dead_code)]
pub const NEOPIXEL: Option<(u8, u8, bool, &str, u8)> = {row};"
    );
    let (mut init, mut park) = ("None".to_string(), String::new());
    if let Some(n) = chain
        && let (Some((port, pin)), Some(req), Some((kind, _))) = (
            port_pin(&n.pin),
            stm32g0_tim_up_request(n.timer),
            TimerKind::of(n.timer),
        )
    {
        let ocm = match kind {
            TimerKind::Compact => "OcmLimited",
            _ => "OcmGp",
        };
        let t = n.timer;
        let c = n.channel.saturating_sub(1);
        init = format!(
            "crate::neopixel::timer_init!({t}, embassy_stm32::pac::TIM{t}, $p.TIM{t}, embassy_stm32::pac::timer::vals::{ocm}::PWM_MODE1, {c}, {}, {port}, {pin}, {}, {req}, $p.DMA1_CH3)",
            n.n, n.af
        );
        park = format!("crate::hal::pin_to_output({port}, {pin}); ");
    }
    let _ = writeln!(
        s,
        "/// Sets the LED timer up (line low) and moves the pin to it; the driver, `None` without a chain or a usable timer clock.
         #[allow(unused_macros)]
macro_rules! neopixel_init {{ ($p:ident) => {{{{ {init} }}}}; }}
#[allow(unused_imports)]
pub(crate) use neopixel_init;
         /// The LED data pin back to a plain GPIO output (its output data is low): terminal paths only (panic, HardFault, bootloader entry).
         #[inline(always)]
pub fn neopixel_park() {{ {park}}}"
    );
    s
}

/// Every pin the firmware forces before init and in the fault handlers
/// (heaters, PWM outputs, STEP and ENABLE of every motor, parked ones included)
/// must be on a GPIO port the chip's safe-level code handles (`ports`:
/// port indices, A = 0): a build error, never a silently skipped pin.
pub fn check_safe_ports(r: &Resources, ports: &[u8]) -> Result<(), String> {
    for (port, n, _) in safe_levels(r) {
        if !ports.contains(&port) {
            let names: String = ports
                .iter()
                .map(|p| char::from(b'A'.saturating_add(*p)))
                .collect();
            return Err(format!(
                "pin P{}{n}: port not handled by the safe-level code (ports {names})",
                char::from(b'A'.saturating_add(port))
            ));
        }
    }
    // A name that is not a port pin cannot be forced either.
    for p in r
        .held
        .iter()
        .map(|p| &p.sig.pin)
        .chain(r.motors.iter().flat_map(|m| [&m.step.pin, &m.enable.pin]))
    {
        if port_pin(p).is_none() {
            return Err(format!("pin {p}: not a GPIO port pin"));
        }
    }
    Ok(())
}

/// The GPIO ports (A = 0) carrying a STEP pin of `r`'s motors, ascending:
/// the build's STEP port list (`board::STEP_PORTS`; a motor's
/// `StepPin::port` is its index here).
pub fn step_ports(r: &Resources) -> Vec<u8> {
    let mut v: Vec<u8> = r
        .motors
        .iter()
        .filter(|m| !m.unused)
        .filter_map(|m| port_pin(&m.step.pin).map(|(p, _)| p))
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// `step-edges "both"`: every driven motor needs a driver on a register
/// bus, for the host to set its CHOPCONF.dedge ([`driver_table`] first).
pub fn both_edges_drivers(r: &Resources) -> Result<(), String> {
    match r.motors.iter().find(|m| !m.unused && m.driver.is_none()) {
        None => Ok(()),
        Some(m) => Err(no_dedge(&m.name)),
    }
}

/// [`both_edges_drivers`] of an RP2040 image's motors.
pub fn rp2040_both_edges_drivers(motors: &[Rp2040Motor]) -> Result<(), String> {
    let bare = |m: &&Rp2040Motor| !m.unused && m.driver_address.is_none();
    match motors.iter().find(bare) {
        None => Ok(()),
        Some(m) => Err(no_dedge(&m.name)),
    }
}

/// The refusal of `step-edges "both"` for motor `name`.
fn no_dedge(name: &str) -> String {
    format!(
        "`step-edges \"both\"`: motor `{name}` has no TMC2209 or TMC5160 on a register bus, so \
         its driver cannot be set to step on both edges; use `step-edges \"rising\"`, or list \
         the motor in `unused-motors`"
    )
}

/// Mark the motors named in `names` **unused**: each stays in the motor
/// table at its board-file index (motor indices always equal the board
/// file's stepper order, which is what the host uses) as an inert slot.
/// Its ENABLE pin is taken and held inactive, its STEP pin stays at the
/// safe level of [`safe_levels`] (driven before clock init, forced by
/// every fault path) and is never stepped, its DIR pin is never configured
/// (the Octopus's MOTOR7: PA14 stays SWCLK), its STEP port does not count
/// towards [`step_ports`], and the device reports it unavailable
/// (`Capabilities::unavailable_motors`; fw-core refuses every motor
/// request to it). `unused-motors`.
pub fn park_motors(r: &mut Resources, names: &[&str]) -> Result<(), String> {
    for n in names {
        match r.motors.iter().position(|m| m.name == *n) {
            None => {
                return Err(format!(
                    "no stepper `{n}` to leave unused (steppers: {})",
                    r.motors
                        .iter()
                        .map(|m| m.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            Some(i) if i >= 8 => {
                return Err(format!(
                    "stepper `{n}` is motor {i}: only motors 0..7 can be left unused (8-bit availability mask)"
                ));
            }
            Some(_) => {}
        }
    }
    for m in &mut r.motors {
        if names.contains(&m.name.as_str()) {
            m.unused = true;
        }
    }
    Ok(())
}

/// A board motor as `motor_groups` reads it: its resource name and
/// whether the build leaves it unused.
pub trait GroupMotor {
    /// The resource name (`"M3"`).
    fn group_name(&self) -> &str;
    /// Left unused by this build (`unused-motors`).
    fn group_unused(&self) -> bool;
}

impl GroupMotor for Motor {
    fn group_name(&self) -> &str {
        &self.name
    }
    fn group_unused(&self) -> bool {
        self.unused
    }
}

impl GroupMotor for Rp2040Motor {
    fn group_name(&self) -> &str {
        &self.name
    }
    fn group_unused(&self) -> bool {
        self.unused
    }
}

/// The motor groups of a `motor-groups` value (`"M3+M4+M5,M1+M2"`:
/// groups separated by `,`, members by `+`, board motor names;
/// `docs/config.md` "Motor groups") as the image's
/// group table: one motor mask per group, unused entries 0. Refused: more
/// than [`crate::motor_group::MAX_MOTOR_GROUPS`] groups, a group of fewer
/// than two motors, a name that is no motor of the board, a motor above 7
/// (the wire's masks are 8 bits), an unused motor (`unused-motors`: a
/// member must be driven), a motor in two groups, and any order but the
/// board's (groups by their lowest motor, members ascending: one spelling,
/// one build hash). The image's merger takes exactly these groups
/// ([`crate::motor_group::groups_valid`]). `motors` is the board's motor
/// table after [`park_motors`].
pub fn motor_groups<T: GroupMotor>(motors: &[T], spec: &str) -> Result<[u8; 4], String> {
    use crate::motor_group::MAX_MOTOR_GROUPS;
    let names = || {
        motors
            .iter()
            .map(|m| m.group_name())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut out = [0u8; MAX_MOTOR_GROUPS];
    let groups: Vec<&str> = spec
        .split(',')
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .collect();
    // An image built with the option carries a group (an empty value
    // would build the group merger with nothing to join).
    if groups.is_empty() {
        return Err(format!(
            "motor groups `{spec}`: no group; give one or more, members joined by `+` (\"M3+M4+M5\"), or leave the option out"
        ));
    }
    if groups.len() > MAX_MOTOR_GROUPS {
        return Err(format!(
            "motor groups `{spec}`: {} groups; an image carries at most {MAX_MOTOR_GROUPS} (one limit table entry per grouping)",
            groups.len()
        ));
    }
    let mut seen = 0u8;
    let mut last_leader: Option<usize> = None;
    for (k, g) in groups.iter().enumerate() {
        let mut mask = 0u8;
        let mut prev: Option<usize> = None;
        let members: Vec<&str> = g
            .split('+')
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .collect();
        if members.len() < 2 {
            return Err(format!(
                "motor group `{g}`: a group has two or more motors, joined by `+` (\"M3+M4+M5\")"
            ));
        }
        for n in members {
            let Some(i) = motors.iter().position(|m| m.group_name() == n) else {
                return Err(format!(
                    "motor group `{g}`: no motor `{n}` (motors: {})",
                    names()
                ));
            };
            if i >= 8 {
                return Err(format!(
                    "motor group `{g}`: motor `{n}` is motor {i}; motor groups hold motors 0 to 7"
                ));
            }
            if motors.get(i).is_some_and(|m| m.group_unused()) {
                return Err(format!(
                    "motor group `{g}`: motor `{n}` is left unused (`unused-motors`); every member is driven"
                ));
            }
            let bit = 1u8 << i;
            if (seen | mask) & bit != 0 {
                return Err(format!(
                    "motor group `{g}`: motor `{n}` is in two groups or named twice"
                ));
            }
            if prev.is_some_and(|p| p > i) {
                return Err(format!(
                    "motor group `{g}`: members in board order (ascending motor index)"
                ));
            }
            prev = Some(i);
            mask |= bit;
        }
        let leader = mask.trailing_zeros() as usize;
        if last_leader.is_some_and(|l| l > leader) {
            return Err(format!(
                "motor groups `{spec}`: groups in board order (by their lowest motor)"
            ));
        }
        last_leader = Some(leader);
        seen |= mask;
        if let Some(o) = out.get_mut(k) {
            *o = mask;
        }
    }
    let driven = motors
        .iter()
        .take(8)
        .enumerate()
        .filter(|(_, m)| !m.group_unused())
        .fold(0u8, |a, (i, _)| a | (1u8 << i));
    if !crate::motor_group::groups_valid(motors.len().min(8), driven, &out) {
        return Err(format!(
            "motor groups `{spec}`: not valid for the board's driven motors"
        ));
    }
    Ok(out)
}

/// The `uart-bus` named `name`, checked to be usable as a driver bus.
fn driver_uart_bus(board: &kiseki_board::Board, name: &str) -> Result<DriverBus, String> {
    let bus = board
        .buses
        .iter()
        .find(|b| b.name == name)
        .ok_or_else(|| format!("no uart-bus `{name}`"))?;
    let BusKind::Uart { pins, mode, idle } = &bus.kind else {
        return Err(format!("bus `{name}` is not a uart-bus"));
    };
    let wiring = match (mode, &pins.tx, &pins.rx) {
        (Some(UartMode::SingleWireResistor), Some(tx), Some(rx)) => BusWiring::Resistor {
            tx: tx.as_str().to_string(),
            rx: rx.as_str().to_string(),
        },
        (Some(UartMode::SingleWireResistor), _, _) => {
            return Err(format!(
                "uart-bus `{name}`: mode \"single-wire-resistor\" needs both tx and rx"
            ));
        }
        (Some(UartMode::SingleWire), Some(tx), None) => {
            BusWiring::HalfDuplexTx(tx.as_str().to_string())
        }
        (Some(UartMode::SingleWire), None, Some(rx)) => {
            BusWiring::HalfDuplexRx(rx.as_str().to_string())
        }
        (Some(UartMode::SingleWire), _, _) => {
            return Err(format!(
                "uart-bus `{name}`: mode \"single-wire\" needs exactly one pin (tx= or rx=, the USART function of the pin)"
            ));
        }
        (None, _, _) => {
            return Err(format!(
                "uart-bus `{name}`: needs a mode (\"single-wire\" or \"single-wire-resistor\")"
            ));
        }
    };
    Ok(DriverBus {
        name: name.to_string(),
        periph: pins.periph.clone(),
        wiring,
        driven: *idle == kiseki_board::model::LineIdle::Driven,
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

/// Interrupt of a USART on the STM32F103 whose TX is `tx` without a remap,
/// the one pin the single-wire driver bus is built on there: USART1 PA9,
/// USART2 PA2, USART3 PB10 (DS5792 Rev 13, Table 5 "High-density
/// STM32F103xC/D/E pin definitions", pp. 32-35; the same default pins on
/// the medium-density parts, DS5319 Rev 20, Table 5). The remapped TX pins
/// (RM0008 Rev 21, section 9.3.8, Tables 52-54, pp. 180-181) and
/// UART4/UART5 are not built. `None` otherwise.
pub fn stm32f103_usart_tx(periph: &str, tx: &str) -> Option<&'static str> {
    match (periph, tx) {
        ("USART1", "PA9") => Some("USART1"),
        ("USART2", "PA2") => Some("USART2"),
        ("USART3", "PB10") => Some("USART3"),
        _ => None,
    }
}

/// Interrupt lines (IT0, IT1) of an FDCAN on the STM32G0B1/G0C1: both
/// instances share them with TIM16 and TIM17 (vector names in
/// embassy-stm32 / stm32-metapac).
pub fn stm32g0_fdcan_irqs(periph: &str) -> Option<(&'static str, &'static str)> {
    match periph {
        "FDCAN1" | "FDCAN2" => Some(("TIM16_FDCAN_IT0", "TIM17_FDCAN_IT1")),
        _ => None,
    }
}

/// STM32F103: what this image would drive or read on PA13/PA14 (SW-DP's
/// pins, kept by the image): the status pin, spare pins, every board
/// resource and bus pin. Empty when nothing is there. build.rs refuses
/// the image otherwise: SW-DP stays on (`chip/f1.rs` releases only the
/// JTAG pins), and a GPIO write never reaches its pins.
pub fn f1_swd_pin_users(
    device: &kiseki_board::Device<'_>,
    led_pin: Option<&str>,
    spare: &[&str],
) -> Vec<String> {
    use kiseki_board::model::DeviceBus;
    let swd = |p: &str| p == "PA13" || p == "PA14";
    let mut users = Vec::new();
    if let Some(led_pin) = led_pin.filter(|p| swd(p)) {
        users.push(format!("the status LED ({led_pin})"));
    }
    for s in spare.iter().filter(|s| swd(s)) {
        users.push(format!("spare pin {s}"));
    }
    for r in &device.board.resources {
        let pins: Vec<String> = match &r.kind {
            ResourceKind::Stepper(s) => {
                let mut v = vec![
                    s.step.pin.to_string(),
                    s.dir.pin.to_string(),
                    s.enable.pin.to_string(),
                ];
                if let Some(d) = &s.driver {
                    v.extend(d.diag.iter().map(|d| d.pin.to_string()));
                    v.extend(d.comm_pin.iter().map(ToString::to_string));
                }
                v
            }
            ResourceKind::Eeprom(d)
            | ResourceKind::SdCard(d)
            | ResourceKind::Accelerometer(d)
            | ResourceKind::Rtd(d) => match &d.bus {
                DeviceBus::Spi { cs, .. } => vec![cs.to_string()],
                _ => Vec::new(),
            },
            ResourceKind::Header(_) => Vec::new(),
            k => k.pin().map(ToString::to_string).into_iter().collect(),
        };
        for p in pins.iter().filter(|p| swd(p)) {
            users.push(format!("{} `{}` ({p})", r.kind.node_type(), r.name));
        }
    }
    for b in &device.board.buses {
        let pins: Vec<String> = match &b.kind {
            BusKind::Uart { pins, .. } => pins
                .tx
                .iter()
                .chain(pins.rx.iter())
                .map(ToString::to_string)
                .collect(),
            BusKind::Spi {
                sck, miso, mosi, ..
            } => vec![sck.to_string(), miso.to_string(), mosi.to_string()],
            BusKind::Spidev { .. } => vec![],
            BusKind::I2c { scl, sda, .. } => vec![scl.to_string(), sda.to_string()],
        };
        for p in pins.iter().filter(|p| swd(p)) {
            users.push(format!("{} `{}` ({p})", b.kind.node_type(), b.name));
        }
    }
    users
}

/// The bxCAN's four interrupt lines on the STM32F103 (TX, RX0, RX1, SCE;
/// stm32-metapac 21.0.0 `stm32f103cb` `Interrupt`, the same numbers on
/// every F103: TX and RX0 are shared with the USB device, which a CAN
/// image never enables (an F1 image has USB or CAN: they share their packet
/// SRAM, `kiseki_board::build_target::usb_can_refusal`); RM0008 Rev 21,
/// Table 63 "Vector table for other STM32F10xxx devices", p. 205).
pub fn stm32f1_bxcan_irqs(periph: &str) -> Option<[&'static str; 4]> {
    match periph {
        "CAN" => Some(["USB_HP_CAN1_TX", "USB_LP_CAN1_RX0", "CAN1_RX1", "CAN1_SCE"]),
        _ => None,
    }
}

/// The interrupt lines (TX, RX0, RX1, SCE) of the CAN link's bxCAN on
/// `chip`, an STM32F4 (stm32-metapac 21.0.0 `Interrupt`, positions 19 to
/// 22 on the F407, F446 and F429). CAN1 only: CAN2 is its slave, its filter
/// banks are in CAN1's registers (RM0090 Rev 23, Figure 335, p. 1072), and
/// no board uses it. `None` for the GD32F425: its CAN is not checked
/// against the bxCAN, and its one board has no CAN port.
pub fn stm32f4_bxcan_irqs(chip: &str, periph: &str) -> Option<[&'static str; 4]> {
    use crate::chip::F4Part;
    match (F4Part::of_chip(chip)?, periph) {
        (F4Part::Stm32, "CAN1") => Some(["CAN1_TX", "CAN1_RX0", "CAN1_RX1", "CAN1_SCE"]),
        _ => None,
    }
}

/// The I2C bus of this build (`i2c-bus`), the eddy probe's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EddyProbeBus {
    /// Peripheral (`"I2C1"`).
    pub periph: String,
    /// SCL pin.
    pub scl: String,
    /// SDA pin.
    pub sda: String,
    /// Where it came from (`board i2c-bus "I2C1-BUS"`, `EXP1.4/EXP1.5`).
    pub source: String,
    /// Its number among the board's `i2c-bus` nodes (file order) when it
    /// is one of them (what the printer config's `EddyProbeBus::Board` names).
    pub board_index: Option<u8>,
}

impl EddyProbeBus {
    /// What the firmware compares the host's requested bus with.
    pub fn built(&self) -> Option<crate::i2c::BuiltBus> {
        let code = |p: &str| port_pin(p).map(|(port, n)| (port << 4) | n);
        Some(crate::i2c::BuiltBus {
            board_index: self.board_index,
            scl: code(&self.scl)?,
            sda: code(&self.sda)?,
        })
    }
}

/// Hardware I2C SCL/SDA alternate functions of the STM32G0B1 (every
/// package): (peripheral, SCL pins, SDA pins). Source: ST DS13560
/// (STM32G0B1xB/xC/xE datasheet), "Alternate function" tables (port A:
/// AF6 I2C1 on PA9/PA10, I2C2 on PA11/PA12, AF8 I2C2 PA6/PA7/PA9/PA10,
/// AF9 I2C3 PA6/PA7; port B: AF6 I2C1 PB6..PB9, I2C2 PB10/PB11/PB13/PB14,
/// I2C3 PB3/PB4, AF8 I2C2 PB3/PB4; port C: AF6 I2C3 PC0/PC1), as encoded
/// in stm32-metapac 21 (embassy-stm32 0.6's pin traits, which also refuse
/// a wrong pin at compile time). Searched in this order (I2C1 first).
pub const STM32G0B1_I2C: [(&str, &[&str], &[&str]); 3] = [
    ("I2C1", &["PA9", "PB6", "PB8"], &["PA10", "PB7", "PB9"]),
    (
        "I2C2",
        &["PA11", "PB10", "PB13", "PA7", "PA9", "PB3"],
        &["PA12", "PB11", "PB14", "PA6", "PA10", "PB4"],
    ),
    ("I2C3", &["PA7", "PB3", "PC0"], &["PA6", "PB4", "PC1"]),
];

/// The first STM32G0B1 I2C peripheral that has `scl` as SCL and `sda` as
/// SDA ([`STM32G0B1_I2C`]).
pub fn stm32g0_i2c(scl: &str, sda: &str) -> Option<&'static str> {
    STM32G0B1_I2C
        .iter()
        .find(|(_, s, d)| s.contains(&scl) && d.contains(&sda))
        .map(|(p, _, _)| *p)
}

/// The STM32F103 I2C the eddy probe's bus is built on, by SCL and SDA pin:
/// I2C2 on PB10/PB11, its only pin set (no remap; DS5792 Rev 13, Table 5,
/// p. 33; RM0008 Rev 21 section 9.3.9, p. 181, remaps I2C1 only), the
/// Sovol Zero toolhead's (K-553). I2C1 is not built.
pub const STM32F103_I2C: &[(&str, &[&str], &[&str])] = &[("I2C2", &["PB10"], &["PB11"])];

/// The I2C of `family` with `scl` as SCL and `sda` as SDA
/// ([`STM32G0B1_I2C`], [`STM32F103_I2C`]; none on the H7).
pub fn i2c_for_pins(family: crate::chip::Family, scl: &str, sda: &str) -> Option<&'static str> {
    use crate::chip::Family;
    let table = match family {
        Family::G0 => &STM32G0B1_I2C[..],
        Family::F1 => STM32F103_I2C,
        Family::H7 | Family::F4 => return None,
    };
    table
        .iter()
        .find(|(_, s, d)| s.contains(&scl) && d.contains(&sda))
        .map(|(p, _, _)| *p)
}

/// The STM32F103 eddy-probe I2C's interrupts and DMA channels: (event
/// interrupt, error interrupt, TX DMA, RX DMA). I2C2: I2C2_EV and I2C2_ER
/// (RM0008 Rev 21, Table 63, p. 206), TX on DMA1 channel 4 and RX on
/// channel 5 (Table 78, p. 282): the channels SPI2 uses too (RX 4, TX 5),
/// shared with the accelerometer when the image has both
/// (`kiseki_fw_support::sensor_dma`, K-553).
pub fn stm32f1_i2c_parts(
    periph: &str,
) -> Option<(&'static str, &'static str, &'static str, &'static str)> {
    match periph {
        "I2C2" => Some(("I2C2_EV", "I2C2_ER", "DMA1_CH4", "DMA1_CH5")),
        _ => None,
    }
}

/// Interrupt of an I2C on the STM32G0B1 (event and error share it).
pub fn stm32g0_i2c_irq(periph: &str) -> Option<&'static str> {
    match periph {
        "I2C1" => Some("I2C1"),
        "I2C2" | "I2C3" => Some("I2C2_3"),
        _ => None,
    }
}

fn signal_pin(board: &kiseki_board::Board, reference: &str) -> Result<String, String> {
    match board.lookup(reference)? {
        Target::HeaderPin { pin, .. } => match &pin.kind {
            HeaderPinKind::Signal { pin, .. } => Ok(pin.as_str().to_string()),
            _ => Err(format!("`{reference}` is not a signal pin")),
        },
        Target::RawPin(p) => Ok(p.as_str().to_string()),
        _ => Err(format!(
            "`{reference}` must be a header pin (`<header>.<number>`) or `@<pin>`"
        )),
    }
}

/// The I2C bus from `i2c-bus` (`cargo fw` derives it from the
/// printer config's `i2c-bus` declaration on this device, user decision
/// 2026-12-08); the eddy probe runs on it. Unset or `off`: no bus (the
/// image never clocks, configures or takes the pins of an I2C bus); a
/// board `i2c-bus` name; or `<scl>,<sda>` as header references
/// (`EXP1.4,EXP1.5`) or `@<pin>`, which must be free (not used on-board,
/// not a spare output pin) and have a hardware I2C function
/// ([`stm32g0_i2c`]). Input slots on those pins become unavailable.
pub fn eddy_probe_bus(
    device: &kiseki_board::Device<'_>,
    spec: Option<&str>,
    res: &mut Resources,
    family: crate::chip::Family,
) -> Result<Option<EddyProbeBus>, String> {
    let board = device.board;
    let index_of = |name: &str| {
        board
            .buses
            .iter()
            .filter(|b| matches!(b.kind, BusKind::I2c { .. }))
            .position(|b| b.name == name)
            .and_then(|i| u8::try_from(i).ok())
    };
    let bus = match spec.map(str::trim) {
        None | Some("") | Some("off") => None,
        Some(s) if !s.contains(',') => match board.bus("i2c-bus", s).map(|b| &b.kind) {
            Some(BusKind::I2c { periph, scl, sda }) => Some(EddyProbeBus {
                periph: periph.clone(),
                scl: scl.as_str().to_string(),
                sda: sda.as_str().to_string(),
                source: format!("board i2c-bus \"{s}\""),
                board_index: index_of(s),
            }),
            _ => {
                return Err(format!("i2c-bus \"{s}\": no i2c-bus `{s}` on the board"));
            }
        },
        Some(s) => {
            let mut it = s.split(',').map(str::trim);
            let (Some(a), Some(b), None) = (it.next(), it.next(), it.next()) else {
                return Err(format!(
                    "i2c-bus \"{s}\": expected a board i2c-bus name or `<scl>,<sda>`"
                ));
            };
            let scl = signal_pin(board, a).map_err(|e| format!("`i2c-bus` SCL: {e}"))?;
            let sda = signal_pin(board, b).map_err(|e| format!("`i2c-bus` SDA: {e}"))?;
            for p in [&scl, &sda] {
                let used = kiseki_board::model::Pin::parse(p)
                    .is_some_and(|pin| device.reserved_pins.contains(&pin));
                if used {
                    return Err(format!("`i2c-bus`: {p} is used on-board"));
                }
                if res.pins.iter().any(|o| o.sig.pin == *p) {
                    return Err(format!(
                        "`i2c-bus`: {p} is also a spare output pin (`spare-pins`)"
                    ));
                }
            }
            if scl == sda {
                return Err("`i2c-bus`: SCL and SDA are the same pin".into());
            }
            let periph = i2c_for_pins(family, &scl, &sda).ok_or_else(|| match family {
                crate::chip::Family::F1 => format!(
                    "`i2c-bus`: SCL on {scl} and SDA on {sda} are not the STM32F103 I2C this firmware builds (I2C2: SCL PB10, SDA PB11; kiseki_fw_support::tables::STM32F103_I2C)"
                ),
                _ => format!(
                    "`i2c-bus`: no STM32G0B1 I2C has SCL on {scl} and SDA on {sda} (hardware I2C only; candidates in kiseki_fw_support::tables::STM32G0B1_I2C)"
                ),
            })?;
            Some(EddyProbeBus {
                periph: periph.to_string(),
                scl,
                sda,
                source: format!("{a}/{b}"),
                board_index: None,
            })
        }
    };
    if let Some(b) = &bus {
        for i in res.inputs.iter_mut() {
            if i.pin == b.scl || i.pin == b.sda {
                i.available = false;
            }
        }
    }
    Ok(bus)
}

/// The accelerometer of this build: an ADXL345 or LIS2DW12 on the board
/// `spi-bus` the `spi-bus` option (`spi-bus`) names
/// ([`spi_bus_accelerometer`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccelBus {
    /// The board resource (`"ADXL345"`).
    pub resource: String,
    /// The chip (the board resource's `kind=`).
    pub kind: kiseki_proto::AccelKind,
    /// The board's `spi-bus` name.
    pub bus: String,
    /// Peripheral (`"SPI2"`); `None`: bit-banged on the pins, no DMA (a
    /// board bus with `peripheral="none"`, a shared one, any on an RP2040).
    pub periph: Option<String>,
    /// SCK pin.
    pub sck: String,
    /// MISO pin.
    pub miso: String,
    /// MOSI pin.
    pub mosi: String,
    /// Chip select (a GPIO).
    pub cs: String,
    /// The STM32 family of the build: picks the DMA channels and their
    /// interrupts ([`accelerometer_render`]). `None`: the RP2040.
    pub family: Option<crate::chip::Family>,
    /// Its wires are the RTD converters' too: one master for both.
    pub shared: bool,
    /// On an RP2040, unless `shared`: chip selects of the board's other
    /// chips on the wires, held high.
    pub idle: Vec<String>,
}

/// Hardware SPI SCK, MISO and MOSI alternate functions of the STM32G0B1
/// (every package): (peripheral, SCK pins, MISO pins, MOSI pins). Source:
/// ST DS13560 Rev 6 (STM32G0B1xB/xC/xE datasheet), Tables 13 to 18 "Port A
/// to E alternate function mapping", pp. 56 to 62. SPI1: AF0 on PA1, PA2,
/// PA5, PA6, PA7, PA11, PA12, PB3, PB4, PB5, PE13, PE14, PE15; AF1 on PD5,
/// PD6, PD8. SPI2: AF0 on PA0, PA3, PA10, PB11, PB13, PB14, PB15; AF1 on
/// PA4, PB2, PB7, PB8, PC2, PC3, PD1, PD3, PD4; AF4 on PA9, PB6; AF5 on
/// PB10 (the EBB36's SPI2: SCK PB10 AF5, MISO PB2 AF1, MOSI PB11 AF0,
/// Table 15 p. 58). SPI3: AF9 on PB3, PB4, PB5; AF4 on PC10, PC11, PC12. The
/// alternate-function numbers themselves are embassy-stm32's (its pin
/// traits, from stm32-metapac, refuse a wrong pin at compile time); this
/// table gives the build a clear message first.
pub const STM32G0B1_SPI: [SpiPins; 3] = [
    (
        "SPI1",
        &["PA1", "PA5", "PB3", "PD8", "PE13"],
        &["PA6", "PA11", "PB4", "PD5", "PE14"],
        &["PA2", "PA7", "PA12", "PB5", "PD6", "PE15"],
    ),
    (
        "SPI2",
        &["PA0", "PB8", "PB10", "PB13", "PD1"],
        &["PA3", "PA9", "PB2", "PB6", "PB14", "PC2", "PD3"],
        &["PA4", "PA10", "PB7", "PB11", "PB15", "PC3", "PD4"],
    ),
    ("SPI3", &["PB3", "PC10"], &["PB4", "PC11"], &["PB5", "PC12"]),
];

/// (peripheral, SCK pins, MISO pins, MOSI pins).
pub type SpiPins = (
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
    &'static [&'static str],
);

/// Whether `periph` has SCK, MISO and MOSI on these pins
/// ([`STM32G0B1_SPI`]).
pub fn stm32g0_spi_fits(periph: &str, sck: &str, miso: &str, mosi: &str) -> bool {
    STM32G0B1_SPI.iter().any(|(p, k, i, o)| {
        *p == periph && k.contains(&sck) && i.contains(&miso) && o.contains(&mosi)
    })
}

/// SPI1 and SPI3 of the STM32H723 (stm32-metapac 21.0.0 `metadata_0422.rs`, from
/// ST's pin data, the source docs/tmc2209.md "Socket lines" uses): SCK
/// PA5, PB3, PG11; MISO PA6, PB4, PG9; MOSI PA7, PB5, PD7, all AF5 (the
/// Octopus's driver sockets: PA5, PA6, PA7). SPI3: SCK PB3, PC10 (AF6);
/// MISO PB4, PC11 (AF6); MOSI PB2, PB5 (AF7), PC12 (AF6), PD6 (AF5) (the
/// Manta's SPI3: PC10, PC11, PC12).
pub const STM32H723_SPI: [SpiPins; 2] = [
    (
        "SPI1",
        &["PA5", "PB3", "PG11"],
        &["PA6", "PB4", "PG9"],
        &["PA7", "PB5", "PD7"],
    ),
    (
        "SPI3",
        &["PB3", "PC10"],
        &["PB4", "PC11"],
        &["PB2", "PB5", "PC12", "PD6"],
    ),
];

/// SPI1 and SPI2 of the STM32F103xB (the F1 build, `stm32f103cb`).
/// The F1 has no per-pin alternate function number: a peripheral reaches
/// its pins through the AFIO remap, one setting for all its pins. SPI1:
/// PA5/PA6/PA7 (SCK/MISO/MOSI) with SPI1_REMAP = 0, PB3/PB4/PB5 with
/// SPI1_REMAP = 1 (RM0008 Rev 21, section 9.3.10, Table 56 "SPI1
/// remapping", p. 181). SPI2: PB13/PB14/PB15, no remap. No SPI3: it is on
/// the high-density parts only (the xC/xD/xE; DS5319 Rev 20, Table 2
/// "STM32F103xx medium-density device features and peripheral counts",
/// p. 10: two SPIs). One entry per remap setting, so a bus that mixes the
/// two SPI1 pin sets is refused here (embassy-stm32's pin traits carry the
/// remap as a type parameter shared by the three pins, and would refuse it
/// at compile time). PB3 and PB4 are JTAG pins at reset; the image releases
/// them (`chip/f1.rs` `release_jtag_pins`). stm32-metapac 21.0.0
/// `stm32f103cb` lists the same pins.
pub const STM32F103_SPI: [SpiPins; 3] = [
    ("SPI1", &["PA5"], &["PA6"], &["PA7"]),
    ("SPI1", &["PB3"], &["PB4"], &["PB5"]),
    ("SPI2", &["PB13"], &["PB14"], &["PB15"]),
];

/// The hardware SPI pin table of a chip family and its name for messages:
/// [`STM32G0B1_SPI`], [`STM32H723_SPI`] (the H7 family), [`STM32F103_SPI`].
pub fn spi_table(family: crate::chip::Family) -> (&'static [SpiPins], &'static str) {
    use crate::chip::Family;
    match family {
        Family::G0 => (&STM32G0B1_SPI, "STM32G0B1_SPI"),
        Family::H7 => (&STM32H723_SPI, "STM32H723_SPI"),
        Family::F1 => (&STM32F103_SPI, "STM32F103_SPI"),
        // No hardware SPI is built for the F4 yet: every hardware bus is
        // refused before the table is looked at (`take_spi_pins`; a
        // bit-banged bus needs no table).
        Family::F4 => (&[], "STM32F4_SPI"),
    }
}

/// The pins a bus option names (`spi-bus` with `kind` `spi-bus`,
/// `i2c-bus` with `i2c-bus`): a board bus by name, or the pins as
/// comma-separated header references or `@<pin>`. Unset, empty or `off`:
/// none. For checks that only need the pins (the F1's SWD pins,
/// [`f1_swd_bus_pins`]); the bus's own checks stay with its builder.
pub fn bus_option_pins(
    board: &kiseki_board::Board,
    kind: &str,
    spec: Option<&str>,
) -> Result<Vec<String>, String> {
    let Some(s) = spec.map(str::trim).filter(|s| !s.is_empty() && *s != "off") else {
        return Ok(Vec::new());
    };
    if !s.contains(',') {
        return Ok(match board.bus(kind, s).map(|b| &b.kind) {
            Some(BusKind::Spi {
                sck, miso, mosi, ..
            }) => vec![sck.to_string(), miso.to_string(), mosi.to_string()],
            Some(BusKind::I2c { scl, sda, .. }) => vec![scl.to_string(), sda.to_string()],
            // No such bus (or a UART bus): the builder says so.
            _ => Vec::new(),
        });
    }
    s.split(',')
        .map(str::trim)
        .map(|r| signal_pin(board, r).map_err(|e| format!("{kind} `{s}`: {e}")))
        .collect()
}

/// STM32F103: refuse bus pins on PA13/PA14, the SWD pins the image keeps
/// ([`f1_swd_pin_users`] covers the board file; this covers the pins a
/// `spi-bus` or `i2c-bus` option names, including header references).
/// `what` names the bus in the message.
pub fn f1_swd_bus_pins(what: &str, pins: &[String]) -> Result<(), String> {
    match pins.iter().find(|p| *p == "PA13" || *p == "PA14") {
        Some(p) => Err(format!(
            "{what} uses {p}: on the STM32F103 PA13/PA14 stay the SWD pins (SWDIO/SWCLK; the image releases only the JTAG pins PA15, PB3, PB4), so the firmware cannot drive or read them"
        )),
        None => Ok(()),
    }
}

/// Refuse socket lines (a driver's own `comm-pin`) where the image cannot
/// run them. Motors left unused ([`park_motors`]) do not count. The build
/// script and `cargo fw` both call this.
///
/// * STM32H7: any pins (TIM6/TIM7 and DMA2 move every line, socket_bus.rs).
/// * STM32F4 (and the GD32F425): any pins (TIM1/TIM8 and DMA2 move every
///   line, socket_bus_f4.rs).
/// * STM32F103 high density (the xD and xE, 64 KiB of SRAM:
///   [`crate::chip::f103_high_density`]): any number of lines on ports A to
///   E (TIM6/TIM7 and DMA2 move every line, socket_bus_f1hd.rs), none on
///   PA13/PA14 (the SWD pins the image keeps). A pin the link uses is
///   refused by the board file (one MCU pin, one resource).
/// * Other STM32F103s (the F103CB, without TIM6/TIM7 and DMA2): one line,
///   on PA12 (socket_bus_f1.rs): one timer (TIM1) paces the line and
///   re-synchronises the receiver on the line's falling edges through its
///   external trigger input, which only PA12 (TIM1_ETR, RM0008 Rev 21
///   Table 46, p. 179; PE7 needs the full remap and a 100-pin package)
///   offers.
/// * Others (the G0, whose DMA does not reach its GPIO ports): none.
///
/// `chip` is the board's MCU (`STM32F103VE`). The message names the motors
/// and the way to build without them (`unused-motors`).
pub fn socket_lines(r: &Resources, chip: &str) -> Result<(), String> {
    use crate::chip::Family;
    let Some(family) = Family::of_chip(chip) else {
        // The RP2040 builds no socket line (`fw/kiseki-fw-rp`).
        return Ok(());
    };
    if family == Family::F4 {
        // The F4 firmware reaches ports A to H (`chip::gpio_block`): port I
        // exists only on the 176-pin parts, and none is built.
        let beyond: Vec<String> = r
            .motors
            .iter()
            .filter(|m| !m.unused)
            .filter_map(|m| m.comm_pin.as_deref().map(|p| (m.name.as_str(), p)))
            .filter(|(_, p)| {
                matches!(p.as_bytes(), [b'P' | b'p', port, _, ..] if port.to_ascii_uppercase() > b'H')
            })
            .map(|(n, p)| format!("{n} ({p})"))
            .collect();
        if !beyond.is_empty() {
            return Err(format!(
                "driver socket lines (`comm-pin`) of stepper {}: on the STM32F4 the lines are built on ports A to H only",
                beyond.join(", ")
            ));
        }
        return Ok(());
    }
    if family == Family::H7 {
        return Ok(());
    }
    let used: Vec<(&str, &str)> = r
        .motors
        .iter()
        .filter(|m| !m.unused)
        .filter_map(|m| m.comm_pin.as_deref().map(|p| (m.name.as_str(), p)))
        .collect();
    if used.is_empty() {
        return Ok(());
    }
    let hd = crate::chip::f103_high_density(chip);
    if hd {
        // Ports A to E (`Family::ports`), pins 0 to 15, not the SWD pins;
        // on the 64-pin package (the 10th character of the name is `R`)
        // only ports A to C and PD0 to PD2.
        let lqfp64 = matches!(chip.as_bytes().get(9), Some(b'R' | b'r'));
        let ok = |p: &str| match p.as_bytes() {
            [b'P' | b'p', port, rest @ ..] => {
                let port = port.to_ascii_uppercase();
                let pin = core::str::from_utf8(rest)
                    .ok()
                    .and_then(|n| n.parse::<u8>().ok());
                (b'A'..=b'E').contains(&port)
                    && pin.is_some_and(|n| n <= 15)
                    && !(port == b'A' && matches!(pin, Some(13 | 14)))
                    // The RE's LQFP64 has no port E and only PD0 to PD2.
                    && !(lqfp64
                        && (port == b'E' || (port == b'D' && pin.is_some_and(|n| n > 2))))
            }
            _ => false,
        };
        let bad: Vec<String> = used
            .iter()
            .filter(|(_, p)| !ok(p))
            .map(|(n, p)| format!("{n} ({p})"))
            .collect();
        if bad.is_empty() {
            return Ok(());
        }
        return Err(format!(
            "driver socket lines (`comm-pin`) of stepper {}: on the STM32F103 the lines are built on the pins the package has of ports A to E (the 64-pin parts: A to C and PD0 to PD2), not on PA13/PA14 (the SWD pins)",
            bad.join(", ")
        ));
    }
    if family == Family::F1 && matches!(used.as_slice(), [(_, "PA12")]) {
        return Ok(());
    }
    let on: Vec<String> = used.iter().map(|(n, p)| format!("{n} ({p})")).collect();
    let names: Vec<&str> = used.iter().map(|(n, _)| *n).collect();
    let why = if family == Family::F1 {
        "on the STM32F103CB the image builds one, on PA12 (TIM1_ETR); several only on the high-density parts (STM32F103xD/xE)"
    } else {
        "they are built for the STM32H7, the STM32F4, the high-density STM32F103 (xD/xE) and, one on PA12, the STM32F103CB"
    };
    Err(format!(
        "driver socket lines (`comm-pin`) of stepper {}: {why}; to build without them leave the motor unused (`firmware {{ unused-motors {}; }}`, unused-motors \"{}\")",
        on.join(", "),
        names
            .iter()
            .map(|n| format!("\"{n}\""))
            .collect::<Vec<_>>()
            .join(" "),
        names.join(",")
    ))
}

/// STM32F103: refuse a bench option spec (`test-pwm-outputs`,
/// `test-neopixel`, `step-mirror`) that names PA13/PA14, the
/// SWD pins the image keeps. Pins are the alphanumeric tokens of the spec
/// (`PB0:TIM3_CH1,PA13:TIM2_CH2[8]`), so it holds whether or not the board
/// file declares `swd` (the board's own check only sees that declaration).
pub fn f1_swd_option_pins(option: &str, spec: &str) -> Result<(), String> {
    let tok = spec
        .split(|c: char| !c.is_ascii_alphanumeric())
        .find(|t| t.eq_ignore_ascii_case("PA13") || t.eq_ignore_ascii_case("PA14"));
    match tok {
        Some(p) => Err(format!(
            "--set {option}={spec} uses {p}: on the STM32F103 PA13/PA14 stay the SWD pins (SWDIO/SWCLK; the image releases only the JTAG pins PA15, PB3, PB4), so the firmware cannot drive or read them"
        )),
        None => Ok(()),
    }
}

/// Whether this build has the driver SPI bus: the `spi-bus` option,
/// which `cargo fw` derives from a printer
/// config's `spi-bus` declaration on this device (user decision
/// 2026-12-08); `off` or unset: none. The bus is opened (clocked,
/// configured, its pins taken) only with the option. Its value is a board
/// `spi-bus` name, or the driver bus's three pins as `<sck>,<miso>,<mosi>`
/// (header references or `@<pin>`): the same wires bit-banged. A name
/// other than the driver bus's leaves the drivers without a bus here (that
/// bus is [`spi_bus_open`]'s or the accelerometer's).
///
/// Without it: no bus, no socket takes SPI modules (a `tmc5160` socket
/// module is refused by [`driver_table`]), and the board's soldered SPI drivers are left unused (parked:
/// [`park_motors`]; their names are returned so the build can say so),
/// since nothing could configure them.
pub fn select_driver_spi(
    board: &kiseki_board::Board,
    res: &mut Resources,
    option: Option<&str>,
) -> Result<Vec<String>, String> {
    let want = option
        .map(str::trim)
        .filter(|v| !v.is_empty() && *v != "off")
        .filter(|v| {
            let drivers = res.driver_spi.as_ref().is_some_and(|b| b.name == *v);
            drivers || board.bus("spi-bus", v).is_none()
        });
    match (want, &mut res.driver_spi) {
        (Some(w), Some(b)) if w == b.name => Ok(Vec::new()),
        (Some(w), Some(b)) if w.contains(',') => {
            let refs: Vec<&str> = w.split(',').map(str::trim).collect();
            let [sck, miso, mosi] = refs[..] else {
                return Err(format!("spi-bus `{w}`: expected `<sck>,<miso>,<mosi>`"));
            };
            let pins = [
                signal_pin(board, sck)?,
                signal_pin(board, miso)?,
                signal_pin(board, mosi)?,
            ];
            if pins != [b.sck.clone(), b.miso.clone(), b.mosi.clone()] {
                return Err(format!(
                    "spi-bus `{w}` (SCK {}, MISO {}, MOSI {}): the board's SPI drivers are on spi-bus `{}` (SCK {}, MISO {}, MOSI {})",
                    pins[0], pins[1], pins[2], b.name, b.sck, b.miso, b.mosi
                ));
            }
            // The same wires, bit-banged.
            b.periph = None;
            Ok(Vec::new())
        }
        (Some(w), Some(b)) => Err(format!(
            "spi-bus `{w}`: the board's SPI drivers are on spi-bus `{}`",
            b.name
        )),
        (Some(w), None) => Err(format!(
            "spi-bus `{w}`: the board has no SPI drivers or sockets on an SPI bus"
        )),
        (None, _) => {
            res.driver_spi = None;
            let soldered: Vec<String> = res
                .motors
                .iter()
                .filter(|m| m.spi_cs.is_some() && !m.unused)
                .map(|m| m.name.clone())
                .collect();
            let names: Vec<&str> = soldered.iter().map(String::as_str).collect();
            park_motors(res, &names).map_err(|e| {
                format!("without the driver SPI bus its soldered SPI drivers are left unused: {e}")
            })?;
            for m in &mut res.motors {
                m.spi_cs = None;
                m.socket_spi = false;
            }
            Ok(soldered)
        }
    }
}

/// Check the driver SPI bus for this build: a hardware bus's pins must be
/// that peripheral's on the chip family ([`spi_table`]); every pin a port
/// pin and no spare output pin. The input slots on its pins become
/// unavailable (the bus drives them).
pub fn driver_spi(res: &mut Resources, family: crate::chip::Family) -> Result<(), String> {
    let Some(b) = res.driver_spi.clone() else {
        return Ok(());
    };
    take_spi_pins(res, &b, family, "driver spi-bus")
}

/// The checks of [`driver_spi`] on bus `b` (`what` names it in errors).
fn take_spi_pins(
    res: &mut Resources,
    b: &DriverSpiBus,
    family: crate::chip::Family,
    what: &str,
) -> Result<(), String> {
    let (sck, miso, mosi) = (b.sck.as_str(), b.miso.as_str(), b.mosi.as_str());
    if let Some(periph) = &b.periph {
        if family == crate::chip::Family::F4 {
            return Err(format!(
                "{what} `{}` ({periph}): no hardware SPI bus is built for the STM32F4 yet; a bus written `peripheral=\"none\"` is bit-banged",
                b.name,
            ));
        }
        let (table, table_name) = spi_table(family);
        let fits = table.iter().any(|(p, k, i, o)| {
            p == periph && k.contains(&sck) && i.contains(&miso) && o.contains(&mosi)
        });
        if !fits {
            return Err(format!(
                "{what} `{}` ({periph} on SCK {sck}, MISO {miso}, MOSI {mosi}) is not a hardware SPI this build serves (kiseki_fw_support::tables::{table_name}); a bus on other pins is bit-banged: `spi-bus \"<name>\" peripheral=\"none\" sck= miso= mosi=`",
                b.name,
            ));
        }
    }
    let mut pins = vec![sck, miso, mosi];
    pins.extend(res.motors.iter().filter_map(|m| m.spi_cs.as_deref()));
    // F1: the bus and its chip selects off the SWD pins.
    if family == crate::chip::Family::F1 {
        let owned: Vec<String> = pins.iter().map(|p| p.to_string()).collect();
        f1_swd_bus_pins(&format!("{what} `{}`", b.name), &owned)?;
    }
    if let Some(p) = pins.iter().find(|p| port_pin(p).is_none()) {
        return Err(format!("{what} `{}`: {p} is not an STM32 port pin", b.name));
    }
    if let Some(p) = pins
        .iter()
        .find(|p| res.pins.iter().any(|o| o.sig.pin == **p))
    {
        return Err(format!(
            "{what} `{}`: {p} is also a spare output pin (`spare-pins`)",
            b.name
        ));
    }
    for i in res.inputs.iter_mut() {
        if pins.contains(&i.pin.as_str()) {
            i.available = false;
        }
    }
    Ok(())
}

/// `board.rs` source for the driver SPI bus, when the driver table routes a
/// driver to it ([`driver_table`] ran: an [`Route::Spi`] entry): its
/// description for the log and the macro that opens it
/// (`driver_spi_bus!`). The chip selects are [`driver_table_render`]'s.
/// A selected bus that no entry uses is [`spi_bus_open`]'s.
pub fn driver_spi_render(r: &Resources) -> String {
    let routed = r
        .motors
        .iter()
        .any(|m| m.driver.is_some_and(|e| e.route == Route::Spi));
    let Some(b) = r.driver_spi.as_ref().filter(|_| routed) else {
        return String::new();
    };
    let (desc, open) = match &b.periph {
        Some(p) => (
            format!("{p} (SCK {}, MISO {}, MOSI {})", b.sck, b.miso, b.mosi),
            format!(
                "crate::driver_spi::Bus::hardware($p.{p}, $p.{}, $p.{}, $p.{})",
                b.sck, b.miso, b.mosi
            ),
        ),
        None => (
            format!(
                "bit-banged (SCK {}, MISO {}, MOSI {})",
                b.sck, b.miso, b.mosi
            ),
            format!(
                "crate::driver_spi::Bus::gpio($p.{}, $p.{}, $p.{})",
                b.sck, b.miso, b.mosi
            ),
        ),
    };
    format!(
        "/// The driver SPI bus for the log.\npub const DRIVER_SPI_BUS: &str = {:?};\n\
         /// Opens the driver SPI bus.\nmacro_rules! driver_spi_bus {{ ($p:ident) => {{ {open} }}; }}\npub(crate) use driver_spi_bus;\n",
        format!("{} {desc}", b.name)
    )
}

/// The build-time driver table:
/// per motor, the register-bus driver from the board file (a soldered
/// TMC2209 on the UART driver bus or on its own line, a soldered TMC5160
/// on the image's SPI bus) or from `modules`, the `socket-modules` option
/// (a TMC2209 module on the socket's line, a TMC5160 module on the image's
/// SPI bus with the socket's line as chip select). Sets [`Motor::driver`];
/// a socket without a listed module, a plain driver and an unused motor
/// get none. Call after [`park_motors`] (unused motors final),
/// [`select_driver_spi`] (the image's SPI bus final) and [`driver_spi`].
///
/// Refused: a module on a motor that is not a board stepper, on a
/// soldered driver or no socket, on a socket without a line, on an unused
/// motor; a `tmc5160` module on a socket whose board names no SPI bus or
/// whose bus is not the image's driver bus (`spi-bus`); modules not
/// in board motor order (the canonical order `cargo fw` writes); a
/// TMC2209 address above 3; a line entry on a chip other than the STM32H7,
/// a UART bus entry on a chip other than the STM32G0, an SPI entry on the
/// STM32F103's hardware SPI (its bit-banged bus is built).
pub fn driver_table(
    board: &kiseki_board::Board,
    res: &mut Resources,
    modules: &[kiseki_board::build_options::SocketModule],
    family: crate::chip::Family,
) -> Result<(), String> {
    use crate::chip::Family;
    use kiseki_board::build_options::SocketModuleKind;
    // The STM32F103xD/xE: lines on any pin (socket_bus_f1hd.rs).
    let f1_hd = crate::chip::f103_high_density(&board.mcu.chip);
    use kiseki_proto::DriverKind as Chip;
    let names = || {
        res.motors
            .iter()
            .map(|m| m.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    // The modules: each on a usable socket, in board motor order.
    let mut last: Option<usize> = None;
    let mut by_motor: Vec<Option<&kiseki_board::build_options::SocketModule>> =
        vec![None; res.motors.len()];
    for m in modules {
        let what = format!("socket module `{}`", m.render());
        let Some(i) = res.motors.iter().position(|x| x.name == m.motor) else {
            return Err(format!(
                "{what}: no stepper `{}` on this board (steppers: {})",
                m.motor,
                names()
            ));
        };
        if last.is_some_and(|l| l >= i) {
            return Err(format!(
                "{what}: the modules are listed in board motor order ({}), each motor once",
                names()
            ));
        }
        last = Some(i);
        let drv = board
            .steppers()
            .find(|(r, _)| r.name == m.motor)
            .and_then(|(_, s)| s.driver.as_ref());
        let sock = match drv {
            Some(d) if d.kind == DriverKind::Socket => d,
            Some(_) => {
                return Err(format!(
                    "{what}: stepper `{}` has a soldered driver",
                    m.motor
                ));
            }
            None => {
                return Err(format!(
                    "{what}: stepper `{}` has no driver socket",
                    m.motor
                ));
            }
        };
        if sock.comm_pin.is_none() {
            return Err(format!(
                "{what}: socket `{}` has no line (`comm-pin`) on this board",
                m.motor
            ));
        }
        let motor = res.motors.get(i).ok_or("motor index")?;
        if motor.unused {
            return Err(format!(
                "{what}: motor `{}` is left unused by this image (`unused-motors`)",
                m.motor
            ));
        }
        match m.kind {
            SocketModuleKind::Tmc2209 if m.address > 3 => {
                return Err(format!("{what}: TMC2209 address {} above 3", m.address));
            }
            SocketModuleKind::Tmc5160 => match &sock.spi {
                None => {
                    return Err(format!(
                        "{what}: socket `{}` names no SPI bus on this board (a TMC5160 module needs the socket's `spi-bus`)",
                        m.motor
                    ));
                }
                Some(sp) if !motor.socket_spi || res.driver_spi.is_none() => {
                    return Err(format!(
                        "{what}: socket `{}` is on spi-bus `{}`, which this image does not open for its drivers (spi-bus \"{}\"; a printer config declares it with `spi-bus`)",
                        m.motor, sp.bus, sp.bus
                    ));
                }
                Some(_) => {}
            },
            SocketModuleKind::Tmc2209 => {}
        }
        if let Some(slot) = by_motor.get_mut(i) {
            *slot = Some(m);
        }
    }
    let stepper_drivers: Vec<Option<&kiseki_board::model::Driver>> =
        board.steppers().map(|(_, s)| s.driver.as_ref()).collect();
    for (i, motor) in res.motors.iter_mut().enumerate() {
        motor.driver = None;
        if motor.unused {
            continue;
        }
        let drv = stepper_drivers.get(i).copied().flatten();
        let entry = match (by_motor.get(i).copied().flatten(), drv) {
            (Some(m), _) => Some(match m.kind {
                SocketModuleKind::Tmc2209 => (Chip::Tmc2209, m.address, Route::Line),
                SocketModuleKind::Tmc5160 => (Chip::Tmc5160, 0, Route::Spi),
            }),
            (None, Some(d)) if d.kind == DriverKind::Tmc2209 => {
                match (motor.driver_address, &d.comm_pin) {
                    (Some(a), _) => Some((Chip::Tmc2209, a, Route::Uart)),
                    (None, Some(_)) => {
                        Some((Chip::Tmc2209, d.comm_address.unwrap_or(0), Route::Line))
                    }
                    (None, None) => None,
                }
            }
            (None, Some(d)) if d.kind == DriverKind::Tmc5160 && motor.spi_cs.is_some() => {
                Some((Chip::Tmc5160, 0, Route::Spi))
            }
            _ => None,
        };
        let Some((kind, address, route)) = entry else {
            continue;
        };
        if kind == Chip::Tmc2209 && address > 3 {
            return Err(format!(
                "stepper `{}`: TMC2209 address {address} above 3",
                motor.name
            ));
        }
        let refusal = match (route, family) {
            (Route::Line, Family::G0) => Some(
                "a driver on its own line (`comm-pin`) is built for the STM32H7, the STM32F4 and the STM32F103 only (its line is moved by timer-paced DMA to and from the GPIO port, which the STM32G0's DMA cannot reach)",
            ),
            // Released only for the reply window: socket_bus_f4.rs.
            (Route::Line, Family::H7 | Family::F1) if motor.line_driven => Some(
                "a line driven between transfers (`comm-pin ... idle=\"driven\"`) is built for the STM32F4 only",
            ),
            // The F103CB: one timer re-synchronised on TIM1_ETR
            // (socket_bus_f1.rs). The high-density parts take any pin here
            // (TIM6/TIM7 and DMA2, socket_bus_f1hd.rs; `socket_lines`
            // checks the ports).
            (Route::Line, Family::F1) if !f1_hd && motor.comm_pin.as_deref() != Some("PA12") => {
                Some(
                    "a driver on its own line (`comm-pin`) is built on the STM32F103CB on PA12 only (TIM1_ETR: the line's receiver re-synchronises on it); on any pin on the high-density parts (STM32F103xD/xE)",
                )
            }
            (Route::Uart, Family::H7 | Family::F4) => {
                Some("a UART driver bus is built for the STM32G0 and the STM32F103 only so far")
            }
            // Driven idle: the F103's pin switching (`driver_bus.rs`,
            // `F1HalfDuplex`); the G0 leaves the pin to the USART.
            (Route::Uart, Family::G0) if res.driver_bus.as_ref().is_some_and(|b| b.driven) => Some(
                "a UART driver bus driven between datagrams (`idle \"driven\"`) is built for the STM32F103 only",
            ),
            // The F103: the single wire on a USART's own TX pin
            // (`driver_bus.rs`, `F1HalfDuplex`).
            (Route::Uart, Family::F1)
                if !res.driver_bus.as_ref().is_some_and(|b| match &b.wiring {
                    BusWiring::HalfDuplexTx(tx) => stm32f103_usart_tx(&b.periph, tx).is_some(),
                    _ => false,
                }) =>
            {
                Some(
                    "a UART driver bus on the STM32F103 is built as a single wire (`mode \"single-wire\"`) on the TX pin of USART1 (PA9), USART2 (PA2) or USART3 (PB10) only",
                )
            }
            (Route::Spi, Family::F1)
                if res.driver_spi.as_ref().is_some_and(|b| b.periph.is_some()) =>
            {
                Some(
                    "SPI drivers on a hardware SPI bus are not built for the STM32F103; write the bus with `peripheral=\"none\"`, bit-banged",
                )
            }
            _ => None,
        };
        if let Some(why) = refusal {
            return Err(format!("stepper `{}`: {why}", motor.name));
        }
        motor.driver = Some(DriverEntry {
            kind,
            address,
            route,
        });
    }
    Ok(())
}

/// The `comm-pin-idle` option (user decision 2026-12-08): the state of each listed socket's comm
/// pin while no driver uses it, set as [`Motor::comm_idle`]. `spi` is the
/// image's `spi-bus` option. Call after [`driver_table`]. Returns the
/// build warnings.
///
/// Refused: a name that is no board stepper, a soldered driver, no socket
/// or a socket without a `comm-pin`; a socket with a table entry (a
/// module); entries not in board motor order (the canonical order `cargo
/// fw` writes), so a duplicate too; a comm pin another part of the
/// build uses; `low` and `pull-down` on a socket whose SPI bus is the one
/// this image opens (`spi`): a fitted SPI module would see its chip select
/// asserted and answer every datagram on the bus. `float` and `untouched`
/// there warn: a fitted SPI module's CSN has no pull of its own.
pub fn comm_pin_idle(
    board: &kiseki_board::Board,
    res: &mut Resources,
    entries: &[(String, kiseki_board::build_options::CommPinIdle)],
    spi: Option<&str>,
) -> Result<Vec<String>, String> {
    use kiseki_board::build_options::CommPinIdle as Idle;
    let names = || {
        let v: Vec<&str> = res.motors.iter().map(|m| m.name.as_str()).collect();
        v.join(", ")
    };
    let all = names();
    // The wires of the SPI bus the image opens, whatever opens it (the
    // drivers' bus, an accelerometer's, a declared bus only opened): the
    // option names a board bus or the pins, so compare wires.
    let opened = bus_option_pins(board, "spi-bus", spi)?;
    let mut warnings = Vec::new();
    let mut last: Option<usize> = None;
    for (name, state) in entries {
        let what = format!("comm-pin-idle `{name}={}`", state.name());
        let Some(i) = res.motors.iter().position(|m| m.name == *name) else {
            return Err(format!(
                "{what}: no stepper `{name}` on this board (steppers: {})",
                all
            ));
        };
        if last.is_some_and(|l| l >= i) {
            return Err(format!(
                "{what}: the entries are listed in board motor order ({}), each socket once",
                all
            ));
        }
        last = Some(i);
        let drv = board
            .steppers()
            .find(|(r, _)| r.name == *name)
            .and_then(|(_, s)| s.driver.as_ref());
        let sock = match drv {
            Some(d) if d.kind == DriverKind::Socket => d,
            Some(_) => {
                return Err(format!(
                    "{what}: stepper `{name}` has a soldered driver, not a socket"
                ));
            }
            None => return Err(format!("{what}: stepper `{name}` has no driver socket")),
        };
        let Some(pin) = sock.comm_pin.as_ref().map(|p| p.as_str().to_string()) else {
            return Err(format!(
                "{what}: socket `{name}` has no line (`comm-pin`) on this board"
            ));
        };
        if res.motors.get(i).is_some_and(|m| m.driver.is_some()) {
            return Err(format!(
                "{what}: socket `{name}` has a module in the driver table: its line is that driver's"
            ));
        }
        if let Some(ohm) = sock.comm_pull_up_ohm
            && matches!(state, Idle::Low | Idle::PullDown)
        {
            return Err(format!(
                "{what}: this board puts a {ohm} ohm pull-up on socket `{name}`'s line (`pull-up-ohm` in the board file): `low` would sink about the line's pull-up current for the life of the image and `pull-down` is overpowered by it; only `pull-up` and `high` change anything here"
            ));
        }
        // Every owner of the pin counted: its motor's own comm pin is one;
        // the endstop and header inputs and the opened bus's wires too.
        let others = res
            .inputs
            .iter()
            .filter(|x| x.available && x.pin == pin)
            .count()
            .saturating_add(opened.iter().filter(|w| **w == pin).count());
        if others > 0 || used_pins(res, &[]).iter().filter(|u| **u == pin).count() > 1 {
            return Err(format!(
                "{what}: pin {pin} is also used by another part of this build"
            ));
        }
        let sock_wires = match &sock.spi {
            Some(sp) => bus_option_pins(board, "spi-bus", Some(&sp.bus))?,
            None => Vec::new(),
        };
        if let Some(sp) = &sock.spi
            && !opened.is_empty()
            && opened == sock_wires
        {
            let bus = sp.bus.as_str();
            match state {
                Idle::Low | Idle::PullDown => {
                    return Err(format!(
                        "{what}: socket `{name}` is on spi-bus `{bus}`, which this image opens: \
                         a fitted SPI module would see its chip select asserted and answer every \
                         datagram on the bus (use `pull-up`, `high` or leave it out)"
                    ));
                }
                Idle::Float | Idle::Untouched => warnings.push(format!(
                    "{what}: socket `{name}` is on spi-bus `{bus}`, which this image opens: a \
                     fitted SPI module's chip select (pin {pin}) has no pull of its own and \
                     would float"
                )),
                Idle::PullUp | Idle::High => {}
            }
        }
        if let Some(m) = res.motors.get_mut(i) {
            m.comm_idle = *state;
        }
    }
    Ok(warnings)
}

/// `board.rs` source for the driver table ([`driver_table`]):
///
/// * `DRIVER` (per motor, the chip and its address) and `DRIVER_ROUTE`
///   (per motor, how it is reached; the driver task dispatches on it);
///   `StepOutput::driver` reads `DRIVER`, so every entry is gated from
///   boot until configured;
/// * `DRIVER_PINS`: per motor, the pin its driver is reached by (line or
///   chip select), for the log;
/// * the pin macros, every pin taken at boot and held for the life of the
///   image: `driver_lines!` (per [`Route::Line`] entry its line, idle as
///   input with pull-up, or driven high for a [`Motor::line_driven`]
///   line, with its (port, pin) for the line's DMA),
///   `driver_cs!` (per [`Route::Spi`] entry its chip select: the soldered
///   `cs=` or the socket's comm pin, push-pull high, user decision
///   2026-12-08), `parked_cs!` (the chip selects of soldered SPI drivers
///   left unused while their bus is selected: push-pull high, so no chip
///   floats onto the bus; the TMC5160's CSN has no internal pull, datasheet
///   Rev. 1.17 p. 12) and `idle_comm_pins!` (every comm pin without an
///   entry, unused motors' included: input with pull-up, user decision
///   2026-12-08). The first
///   two are rendered only when an entry uses them (their users are built
///   under `cfg(driver_lines)` and `cfg(driver_spi)`).
pub fn driver_table_render(r: &Resources) -> String {
    let kind = |k: kiseki_proto::DriverKind| match k {
        kiseki_proto::DriverKind::Tmc2209 => "Tmc2209",
        kiseki_proto::DriverKind::Tmc5160 => "Tmc5160",
    };
    let route = |x: Route| match x {
        Route::None => "None",
        Route::Uart => "Uart",
        Route::Line => "Line",
        Route::Spi => "Spi",
    };
    let drivers: Vec<String> = r
        .motors
        .iter()
        .map(|m| match &m.driver {
            Some(e) => format!(
                "Some((kiseki_proto::DriverKind::{}, {}))",
                kind(e.kind),
                e.address
            ),
            None => "None".to_string(),
        })
        .collect();
    let routes: Vec<String> = r
        .motors
        .iter()
        .map(|m| {
            format!(
                "kiseki_fw_support::driver_route::Route::{}",
                route(m.driver.map_or(Route::None, |e| e.route))
            )
        })
        .collect();
    // The pin a motor's driver is reached by.
    let pin_of = |m: &Motor| -> Option<String> {
        match m.driver?.route {
            Route::Line => m.comm_pin.clone(),
            Route::Spi => m.spi_cs.clone().or_else(|| m.comm_pin.clone()),
            Route::Uart | Route::None => None,
        }
    };
    let pins: Vec<String> = r
        .motors
        .iter()
        .map(|m| format!("{:?}", pin_of(m).unwrap_or_else(|| "-".into())))
        .collect();
    let mut s = format!(
        "/// The driver table: per motor, its register-bus driver (chip, address); board file + socket modules.\n\
         #[allow(dead_code)]\npub const DRIVER: [Option<(kiseki_proto::DriverKind, u8)>; MOTOR_COUNT] = [{}];\n\
         /// Per motor, how its driver is reached.\n\
         #[allow(dead_code)]\npub const DRIVER_ROUTE: [kiseki_fw_support::driver_route::Route; MOTOR_COUNT] = [{}];\n\
         /// Per motor, the line or chip select of its driver, for the log.\n\
         #[allow(dead_code)]\npub const DRIVER_PINS: [&str; MOTOR_COUNT] = [{}];\n",
        drivers.join(", "),
        routes.join(", "),
        pins.join(", "),
    );
    let per_motor = |want: Route, f: &dyn Fn(&str) -> String| -> Option<String> {
        let v: Vec<String> = r
            .motors
            .iter()
            .map(
                |m| match pin_of(m).filter(|_| m.driver.is_some_and(|e| e.route == want)) {
                    Some(p) => format!("Some({})", f(&p)),
                    None => "None".to_string(),
                },
            )
            .collect();
        v.iter().any(|x| x != "None").then(|| v.join(", "))
    };
    // A line's pin is one motor's, so its idle state is found by pin.
    let driven = |p: &str| {
        r.motors
            .iter()
            .any(|m| m.line_driven && m.comm_pin.as_deref() == Some(p))
    };
    if let Some(v) = per_motor(Route::Line, &|p| {
        let (port, n) = port_pin(p).unwrap_or((u8::MAX, u8::MAX));
        let f = if driven(p) { "line_driven" } else { "line" };
        format!("crate::drivers::{f}($p.{p}, ({port}, {n}))")
    }) {
        let _ = writeln!(
            s,
            "/// Takes the drivers' lines (idle: input with pull-up, or driven high).\nmacro_rules! driver_lines {{ ($p:ident) => {{ [{v}] }}; }}\npub(crate) use driver_lines;"
        );
    }
    if let Some(v) = per_motor(Route::Spi, &|p| format!("crate::drivers::cs($p.{p})")) {
        let _ = writeln!(
            s,
            "/// Takes the SPI drivers' chip selects (push-pull high).\nmacro_rules! driver_cs {{ ($p:ident) => {{ [{v}] }}; }}\npub(crate) use driver_cs;"
        );
    }
    let parked: Vec<String> = r
        .motors
        .iter()
        .filter(|m| m.unused)
        .filter_map(|m| m.spi_cs.as_ref())
        .map(|p| format!("crate::drivers::cs($p.{p})"))
        .collect();
    let _ = writeln!(
        s,
        "/// Takes the chip selects of unused soldered SPI drivers (held high).\nmacro_rules! parked_cs {{ ($p:ident) => {{ {{ let cs: [embassy_stm32::gpio::Output<'static>; {}] = [{}]; cs }} }}; }}\npub(crate) use parked_cs;",
        parked.len(),
        parked.join(", ")
    );
    // The comm pins without a driver entry in their idle state
    // (`comm-pin-idle`, default pull-up); `untouched` ones are not taken.
    let idle: Vec<String> = r
        .motors
        .iter()
        .filter(|m| m.driver.is_none())
        .filter_map(|m| m.comm_pin.as_ref().map(|p| (p, m.comm_idle)))
        .filter_map(|(p, st)| {
            use kiseki_board::build_options::CommPinIdle as I;
            let f = match st {
                I::PullUp => "idle",
                I::PullDown => "idle_pull_down",
                I::Float => "idle_float",
                I::Low => "idle_low",
                I::High => "idle_high",
                I::Untouched => return None,
            };
            Some(format!("crate::drivers::{f}($p.{p})"))
        })
        .collect();
    // The UART driver bus's pins when no entry uses the bus (the EBB36's
    // only motor unused): the same rest state as any entry-less comm pin.
    let bus_pins: Vec<String> = match r.driver_bus.as_ref().map(|b| &b.wiring) {
        Some(_)
            if r.motors
                .iter()
                .any(|m| m.driver.is_some_and(|e| e.route == Route::Uart)) =>
        {
            Vec::new()
        }
        Some(BusWiring::Resistor { tx, rx }) => vec![tx.clone(), rx.clone()],
        Some(BusWiring::HalfDuplexTx(p) | BusWiring::HalfDuplexRx(p)) => vec![p.clone()],
        None => Vec::new(),
    };
    let idle: Vec<String> = idle
        .into_iter()
        .chain(
            bus_pins
                .iter()
                .map(|p| format!("crate::drivers::idle($p.{p})")),
        )
        .collect();
    let _ = writeln!(
        s,
        "/// Takes the comm pins without a driver entry, each in its `comm-pin-idle` state (default: input with pull-up).\nmacro_rules! idle_comm_pins {{ ($p:ident) => {{ {{ let pins: [embassy_stm32::gpio::Flex<'static>; {}] = [{}]; pins }} }}; }}\npub(crate) use idle_comm_pins;",
        idle.len(),
        idle.join(", ")
    );
    s
}

/// The accelerometer of this build: the `accelerometer` option
/// (`accelerometer`, a board resource; `cargo fw` sets it from
/// an `accelerometer` node, user decision 2026-12-08), read on the SPI bus
/// the `spi-bus` option names, which must be the board bus the sensor is
/// on. `None`: no accelerometer option. Refused: the sensor's bus not
/// named (the pin form included), unless the sensor is on the RTD
/// converters' wires ([`Resources::rtd`], [`accelerometer_on_rtd_bus`]), and a bus that
/// carries the board's SPI drivers as well (the two tasks do not share one
/// SPI peripheral; bean ksk-lcxp). A name that is no SPI accelerometer is
/// passed on for [`accelerometer`] to refuse. Call before
/// [`select_driver_spi`], which then gets no bus.
pub fn spi_bus_accelerometer(
    board: &kiseki_board::Board,
    res: &Resources,
    spi: Option<&str>,
    accel: Option<&str>,
) -> Result<Option<String>, String> {
    use kiseki_board::model::{DeviceBus, ResourceKind};
    let Some(a) = accel
        .map(str::trim)
        .filter(|v| !v.is_empty() && *v != "off")
    else {
        return Ok(None);
    };
    let a = a.to_string();
    if let Some(ResourceKind::Accelerometer(d)) = board.resource(&a).map(|r| &r.kind)
        && let DeviceBus::Spi { bus, .. } = &d.bus
    {
        if !accelerometer_on_rtd_bus(res) {
            accelerometer_bus_declared(board, &a, spi)?;
        }
        if res.driver_spi.as_ref().is_some_and(|d| d.name == *bus) {
            return Err(format!(
                "spi-bus `{bus}` carries both the board's SPI drivers and accelerometer `{a}`: one SPI bus is not shared between the drivers and the accelerometer"
            ));
        }
    }
    Ok(Some(a))
}

/// Whether the image's accelerometer is on the RTD converters' wires: its
/// bus is then theirs, and `spi-bus` may name the drivers' or another.
pub fn accelerometer_on_rtd_bus(res: &Resources) -> bool {
    res.rtd.as_ref().is_some_and(|b| b.accelerometer.is_some())
}

/// The `spi-bus` option `spi` names the board bus of accelerometer `a` (an
/// `a` that is no SPI accelerometer passes: [`accelerometer_bus`] refuses it).
fn accelerometer_bus_declared(
    board: &kiseki_board::Board,
    a: &str,
    spi: Option<&str>,
) -> Result<(), String> {
    use kiseki_board::model::{DeviceBus, ResourceKind};
    match board.resource(a).map(|r| &r.kind) {
        Some(ResourceKind::Accelerometer(d)) => match &d.bus {
            DeviceBus::Spi { bus, .. } if spi.map(str::trim) != Some(bus.as_str()) => Err(format!(
                "accelerometer `{a}` is on spi-bus `{bus}`, which the build does not open: declare it (spi-bus \"{bus}\"; the board bus by name, not its pins)"
            )),
            _ => Ok(()),
        },
        _ => Ok(()),
    }
}

/// A declared bus that no task of this build drives, to be opened all the
/// same (clocked, configured, its pins taken; user decision 2026-12-08):
/// the `spi-bus` option without an accelerometer, naming a board bus other
/// than the driver bus, or the driver bus when the driver table routes no
/// driver to it (every motor on it left unused, or sockets on it with no
/// SPI module). Call after [`select_driver_spi`], [`driver_spi`] and
/// [`driver_table`]. Checks the pins and takes their input slots as
/// [`driver_spi`] does.
pub fn spi_bus_open(
    board: &kiseki_board::Board,
    res: &mut Resources,
    spi: Option<&str>,
    accel: bool,
    family: crate::chip::Family,
) -> Result<Option<DriverSpiBus>, String> {
    let Some(w) = spi.map(str::trim).filter(|v| !v.is_empty() && *v != "off") else {
        return Ok(None);
    };
    if accel {
        return Ok(None);
    }
    if let Some(b) = &res.driver_spi {
        let used = res
            .motors
            .iter()
            .any(|m| m.driver.is_some_and(|e| e.route == Route::Spi));
        return Ok((!used).then(|| b.clone()));
    }
    let b = driver_spi_bus(board, w)?;
    take_spi_pins(res, &b, family, "spi-bus")?;
    Ok(Some(b))
}

/// `board.rs` source for a bus [`spi_bus_open`] gives: its description for
/// the log and the macro that opens it.
pub fn spi_bus_open_render(b: &DriverSpiBus) -> String {
    let pins = format!("$p.{}, $p.{}, $p.{}", b.sck, b.miso, b.mosi);
    let open = match &b.periph {
        Some(p) => format!("crate::spi_open::hardware($p.{p}, {pins})"),
        None => format!("crate::spi_open::gpio({pins})"),
    };
    format!(
        "/// The declared SPI bus nothing here drives, for the log.\npub const OPEN_SPI_BUS: &str = {:?};\n\
         /// Opens it.\nmacro_rules! open_spi_bus {{ ($p:ident) => {{ {open} }}; }}\npub(crate) use open_spi_bus;\n",
        b.name
    )
}

/// The accelerometer `name` (from [`spi_bus_accelerometer`]): an
/// `accelerometer` of the board with `kind="adxl345"` or `kind="lis2dw12"`
/// on a `spi-bus` whose pins a SPI peripheral of the family serves
/// ([`spi_table`]), or a bit-banged one (`peripheral="none"`, or the RTD
/// converters' wires) on any port pins. Families: the STM32G0 (any SPI: DMAMUX picks the DMA
/// channels) and the STM32F103, in hardware on SPI2 (its DMA requests are fixed: SPI2
/// RX on DMA1 channel 4, TX on channel 5, RM0008 Rev 21, section 13.3.7,
/// Table 78 "Summary of DMA1 requests for each channel", p. 282; SPI1 and
/// SPI3 are not wired up). The H7 is refused (not checked: no H7 board has
/// a sensor fitted). Input slots on its pins become unavailable.
pub fn accelerometer(
    device: &kiseki_board::Device<'_>,
    spec: &str,
    res: &mut Resources,
    family: crate::chip::Family,
) -> Result<AccelBus, String> {
    use crate::chip::Family;
    let name = spec.trim();
    if matches!(family, Family::H7 | Family::F4) {
        return Err(format!(
            "accelerometer `{name}`: the accelerometer is read by the STM32G0, STM32F103 and RP2040 firmware only so far (not the {})",
            if family == Family::H7 {
                "STM32H7"
            } else {
                "STM32F4"
            }
        ));
    }
    let shared = accelerometer_on_rtd_bus(res);
    let bus = accelerometer_bus(device.board, name, Some(family), shared)?;
    let pins = [&bus.sck, &bus.miso, &bus.mosi, &bus.cs];
    if let Some(p) = pins
        .iter()
        .find(|p| res.pins.iter().any(|o| o.sig.pin == ***p))
    {
        return Err(format!(
            "accelerometer `{name}`: {p} is also a spare output pin (`spare-pins`)"
        ));
    }
    if let Some(b) = res.rtd.as_ref().filter(|_| !shared)
        && let Some(p) = pins.iter().find(|p| rtd_pins(b).any(|r| r == p.as_str()))
    {
        return Err(format!("accelerometer `{name}`: {p} is also an rtd's"));
    }
    for i in res.inputs.iter_mut() {
        if pins.contains(&&i.pin) {
            i.available = false;
        }
    }
    Ok(bus)
}

/// The board accelerometer `name` with its bus, checked against the chip
/// (`family`: an STM32's, `None`: the RP2040). `shared`: on the RTD
/// converters' wires.
fn accelerometer_bus(
    board: &kiseki_board::Board,
    name: &str,
    family: Option<crate::chip::Family>,
    shared: bool,
) -> Result<AccelBus, String> {
    use crate::chip::Family;
    use kiseki_board::model::{DeviceBus, ResourceKind};
    let list = || {
        let v: Vec<&str> = board
            .resources
            .iter()
            .filter(|r| matches!(r.kind, ResourceKind::Accelerometer(_)))
            .map(|r| r.name.as_str())
            .collect();
        if v.is_empty() {
            "the board has none".to_string()
        } else {
            format!("the board's: {}", v.join(", "))
        }
    };
    let Some(ResourceKind::Accelerometer(dev)) = board.resource(name).map(|r| &r.kind) else {
        return Err(format!(
            "accelerometer `{name}`: no accelerometer `{name}` on the board ({})",
            list()
        ));
    };
    let Some(kind) = dev
        .kind
        .as_deref()
        .and_then(kiseki_proto::AccelKind::from_board_kind)
    else {
        return Err(format!(
            "accelerometer `{name}`: the chip is {}; only the ADXL345 (`adxl345`) and the LIS2DW12 (`lis2dw12`) are supported",
            dev.kind
                .as_deref()
                .map_or("not named (no `kind=`)".to_string(), |k| format!("`{k}`"))
        ));
    };
    let DeviceBus::Spi { bus, cs } = &dev.bus else {
        return Err(format!(
            "accelerometer `{name}`: only an accelerometer on SPI is supported"
        ));
    };
    let Some(BusKind::Spi {
        periph,
        sck,
        miso,
        mosi,
    }) = board.bus("spi-bus", bus).map(|b| &b.kind)
    else {
        return Err(format!(
            "accelerometer `{name}`: its spi-bus `{bus}` is not on the board"
        ));
    };
    let (sck, miso, mosi, cs) = (sck.as_str(), miso.as_str(), mosi.as_str(), cs.as_str());
    // Shared wires are bit-banged, and so is every bus of an RP2040 image.
    let periph = periph.as_ref().filter(|_| !shared && family.is_some());
    if let (Some(periph), Some(family)) = (periph, family) {
        let (table, table_name) = spi_table(family);
        let fits = table.iter().any(|(p, k, i, o)| {
            p == periph && k.contains(&sck) && i.contains(&miso) && o.contains(&mosi)
        });
        if !fits {
            return Err(format!(
                "accelerometer `{name}`: spi-bus `{bus}` ({periph} on SCK {sck}, MISO {miso}, MOSI {mosi}) is not a {} SPI this build serves (kiseki_fw_support::tables::{table_name})",
                table_name.strip_suffix("_SPI").unwrap_or(table_name)
            ));
        }
        if family == Family::F1 && periph != "SPI2" {
            return Err(format!(
                "accelerometer `{name}`: spi-bus `{bus}` is {periph}; on the STM32F103 a hardware SPI accelerometer is read on SPI2 only so far (its DMA1 channels 4 and 5)"
            ));
        }
    }
    let pins = [sck, miso, mosi, cs];
    let known = |p: &str| match family {
        Some(_) => port_pin(p).is_some(),
        None => bank_pin(p).is_some(),
    };
    if !pins.iter().all(|p| known(p)) {
        return Err(format!(
            "accelerometer `{name}`: a pin of {pins:?} is not a GPIO pin of the chip"
        ));
    }
    let wires = [sck, miso, mosi].map(str::to_string);
    let idle = if family.is_some() || shared {
        Vec::new()
    } else {
        kiseki_board::rtd::other_chip_selects(board, &wires, &[cs])
    };
    Ok(AccelBus {
        resource: name.to_string(),
        kind,
        bus: bus.clone(),
        periph: periph.cloned(),
        sck: sck.to_string(),
        miso: miso.to_string(),
        mosi: mosi.to_string(),
        cs: cs.to_string(),
        family,
        shared,
        idle: idle.into_iter().map(|(_, p)| p).collect(),
    })
}

/// `board.rs` source for the accelerometer: the chip's type for the
/// sampling task, its SPI peripheral's type (for its kernel clock), its
/// bus for the log, the parts macro (SPI, SCK, MISO, MOSI, CS, the DMA
/// channels) and the DMA interrupt binding. STM32G0B1: TX on DMA1 channel
/// 4, RX on channel 5 (DMAMUX routes any request; both channels share one
/// vector). STM32F103 (SPI2 only, [`accelerometer`]): RX on DMA1 channel
/// 4, TX on channel 5, the fixed SPI2 requests (RM0008 Rev 21, Table 78,
/// p. 282), one vector each.
///
/// A bit-banged bus ([`AccelBus::periph`] `None`) has only its pins, which
/// the parts macro opens: no SPI, no DMA channel, no interrupt
/// (`soft_spi_bus.rs`). On the RTD converters' wires
/// ([`AccelBus::shared`]) only the chip select is left, `accel_cs!`: the
/// master is `rtd.rs`'s.
///
/// `shared_dma`: the image also has the eddy probe's I2C on the same DMA
/// channels (the F103's DMA1 channels 4 and 5, K-553): the parts then
/// carry no DMA channel (the accelerometer task takes them from the
/// image's `kiseki_fw_support::sensor_dma::DmaShare`) and the interrupt
/// bindings are the eddy probe bus's (`AccelIrqs` is re-exported there).
pub fn accelerometer_render(a: &AccelBus, shared_dma: bool) -> String {
    use crate::chip::Family;
    let chip = match a.kind {
        kiseki_proto::AccelKind::Adxl345 => "adxl345::Adxl345",
        kiseki_proto::AccelKind::Lis2dw12 => "lis2dw12::Lis2dw12",
    };
    let head = format!(
        "/// The accelerometer's chip ({res}, `kind=\"{kind}\"`): the sampling task's `AccelChip`.\n\
         pub type AccelChip = kiseki_fw_support::{chip};\n\
         /// The accelerometer's SPI bus ({res} on spi-bus {bus:?}): name, SCK, MISO, MOSI, CS.\n\
         pub const ACCEL_BUS: (&str, &str, &str, &str, &str) = ({bus:?}, {sck:?}, {miso:?}, {mosi:?}, {cs:?});\n",
        res = a.resource,
        kind = a.kind.board_kind(),
        bus = a.bus,
        sck = a.sck,
        miso = a.miso,
        mosi = a.mosi,
        cs = a.cs,
    );
    if a.shared {
        return format!(
            "{head}\
             /// Takes the accelerometer's chip select, high; its wires are the RTD converters' (`rtd_pins!`).\n\
             macro_rules! accel_cs {{ ($p:ident) => {{ {} }}; }}\npub(crate) use accel_cs;\n",
            gpio_out(a.family, &a.cs, true)
        );
    }
    let Some(periph) = &a.periph else {
        let hal = if a.family.is_some() {
            "embassy_stm32"
        } else {
            "embassy_rp"
        };
        let idle: Vec<String> = a.idle.iter().map(|p| gpio_out(a.family, p, true)).collect();
        return format!(
            "{head}\
             /// The accelerometer's pins (`accel_parts!`), bit-banged.\n\
             pub struct AccelParts {{ pub sck: AccelOut, pub miso: AccelIn, pub mosi: AccelOut, pub cs: AccelOut, pub idle: [AccelOut; ACCEL_IDLE] }}\n\
             /// Chips on their wires that nothing reads.\npub const ACCEL_IDLE: usize = {n};\n\
             /// An output of theirs.\npub type AccelOut = {hal}::gpio::Output<'static>;\n\
             /// Their input.\npub type AccelIn = {hal}::gpio::Input<'static>;\n\
             /// Opens the accelerometer's pins: chip select and SCK high (idle in mode 3), MISO with its pull-up (no chip reads all ones), and the chip selects of the other chips on the wires, high.\n\
             macro_rules! accel_parts {{ ($p:ident) => {{ crate::board::AccelParts {{ cs: {cs}, sck: {sck}, mosi: {mosi}, miso: {miso}, idle: [{idle}] }} }}; }}\npub(crate) use accel_parts;\n",
            n = idle.len(),
            idle = idle.join(", "),
            cs = gpio_out(a.family, &a.cs, true),
            sck = gpio_out(a.family, &a.sck, true),
            mosi = gpio_out(a.family, &a.mosi, false),
            miso = gpio_in(a.family, &a.miso),
        );
    };
    let (tx, rx, irqs) = match a.family {
        Some(Family::F1) => (
            "DMA1_CH5",
            "DMA1_CH4",
            "DMA1_CHANNEL4 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH4>; DMA1_CHANNEL5 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH5>;",
        ),
        // The H7 and the F4 are refused by `accelerometer`; the RP2040's
        // bus is bit-banged.
        _ => (
            "DMA1_CH4",
            "DMA1_CH5",
            "DMA1_CH4_7_DMA2_CH1_5_DMAMUX1_OVR => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH4>, embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH5>;",
        ),
    };
    let (dma_fields, dma_take, irq_struct) = if shared_dma {
        (
            String::new(),
            String::new(),
            "/// The interrupt bindings: the eddy probe bus's (shared DMA channels).\n".to_string(),
        )
    } else {
        (
            format!(
                ", pub tx: embassy_stm32::Peri<'static, embassy_stm32::peripherals::{tx}>, pub rx: embassy_stm32::Peri<'static, embassy_stm32::peripherals::{rx}>"
            ),
            format!(", tx: $p.{tx}, rx: $p.{rx}"),
            format!("embassy_stm32::bind_interrupts!(pub struct AccelIrqs {{ {irqs} }});\n"),
        )
    };
    format!(
        "{head}\
         /// The accelerometer's SPI peripheral.\n\
         pub type AccelSpi = embassy_stm32::peripherals::{periph};\n\
         /// The accelerometer's SPI pins (SCK, MISO, MOSI, CS).\n\
         #[allow(dead_code)] pub type AccelSck = embassy_stm32::peripherals::{sck};\n\
         #[allow(dead_code)] pub type AccelMiso = embassy_stm32::peripherals::{miso};\n\
         #[allow(dead_code)] pub type AccelMosi = embassy_stm32::peripherals::{mosi};\n\
         /// The accelerometer's peripherals (`accel_parts!`).\n\
         pub struct AccelParts {{ pub spi: embassy_stm32::Peri<'static, embassy_stm32::peripherals::{periph}>, pub sck: embassy_stm32::Peri<'static, embassy_stm32::peripherals::{sck}>, pub miso: embassy_stm32::Peri<'static, embassy_stm32::peripherals::{miso}>, pub mosi: embassy_stm32::Peri<'static, embassy_stm32::peripherals::{mosi}>, pub cs: embassy_stm32::Peri<'static, embassy_stm32::peripherals::{cs}>{dma_fields} }}\n\
         /// Takes the accelerometer's peripherals.\n\
         macro_rules! accel_parts {{ ($p:ident) => {{ crate::board::AccelParts {{ spi: $p.{periph}, sck: $p.{sck}, miso: $p.{miso}, mosi: $p.{mosi}, cs: $p.{cs}{dma_take} }} }}; }}\npub(crate) use accel_parts;\n\
         {irq_struct}",
        sck = a.sck,
        miso = a.miso,
        mosi = a.mosi,
        cs = a.cs,
    )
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
         pub const MOTOR_NAMES: [&str; MOTOR_COUNT] = [{}];\n\
         /// `false`: an unused motor (inert slot, index kept; `unused-motors`).\n\
         pub const MOTOR_AVAILABLE: [bool; MOTOR_COUNT] = {:?};",
        r.motors.len(),
        names(r.motors.iter().map(|m| m.name.as_str()).collect()),
        r.motors.iter().map(|m| !m.unused).collect::<Vec<_>>()
    );
    let ports = step_ports(r);
    let _ = writeln!(
        s,
        "/// GPIO ports (A = 0) carrying a STEP pin, ascending; a motor's step slot words are indexed by position here.\n\
         pub const STEP_PORTS: [u8; {}] = {:?};",
        ports.len(),
        ports
    );
    let _ = writeln!(
        s,
        "/// Exposed output pins (spare pins only); pin index = position.\n\
         pub const PIN_COUNT: usize = {};\n\
         /// Pin names by index (for logs; never on the wire).\n\
         pub const PIN_NAMES: [&str; PIN_COUNT] = [{}];\n\
         /// MCU pin of each exposed pin.\n\
         pub const PIN_MCU: [&str; PIN_COUNT] = [{}];",
        r.pins.len(),
        names(r.pins.iter().map(|p| p.name.as_str()).collect()),
        names(r.pins.iter().map(|p| p.sig.pin.as_str()).collect()),
    );
    let list = |v: Vec<String>| v.join(", ");
    let _ = writeln!(
        s,
        "/// Heaters, then PWM outputs: inactive from boot, driven only by fw-core thermal logic (never toggle pins).\n\
         pub const HELD_NAMES: [&str; {}] = [{}];\n\
         /// Takes the heater and PWM output pins and drives them inactive.\n\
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
        "/// Heaters at the front of `HELD_NAMES`, PWM outputs after them (then parked pins: held, never switched).\n\
         pub const HEATER_COUNT: usize = {};\n\
         /// PWM outputs.\n\
         pub const PWM_OUTPUT_COUNT: usize = {};\n\
         /// ADC channels (board `thermistor`s in order; with an RTD converter the ones used).\n\
         pub const ADC_COUNT: usize = {};\n\
         /// ADC channel names and pins (for logs).\n\
         pub const ADC_NAMES: [&str; ADC_COUNT] = [{}];\n\
         /// Unused motors (`unused-motors`: inert slots keeping their index; `tables::park_motors`).\n\
         pub const MOTORS_PARKED: [&str; {}] = [{}];",
        r.heaters,
        pwm_outputs(r).len(),
        r.adc.len(),
        names(r.adc.iter().map(|a| a.0.as_str()).collect()),
        r.motors.iter().filter(|m| m.unused).count(),
        names(
            r.motors
                .iter()
                .filter(|m| m.unused)
                .map(|m| m.name.as_str())
                .collect()
        ),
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
        "/// Input table (board `input`s, then free header pins); input index = position.\n\
         pub const INPUT_COUNT: usize = {};\n\
         /// Input names by index (for logs; never on the wire).\n\
         pub const INPUT_NAMES: [&str; INPUT_COUNT] = [{}];\n\
         /// Takes the input pins (released: input, MCU pull off; `unavailable`\n\
         /// for a slot whose pin is a spare output pin).\n\
         macro_rules! inputs {{ ($p:ident) => {{ [{}] }}; }}\npub(crate) use inputs;",
        r.inputs.len(),
        names(r.inputs.iter().map(|p| p.name.as_str()).collect()),
        list(
            r.inputs
                .iter()
                .map(|p| if p.available {
                    format!("crate::hal::InputSlot::new($p.{})", p.pin)
                } else {
                    "crate::hal::InputSlot::unavailable()".to_string()
                })
                .collect()
        )
    );
    let safe = safe_levels(r);
    let _ = writeln!(
        s,
        "/// (port, pin, high) driven at boot: enables, STEP, heaters, PWM outputs inactive.\n\
         pub const SAFE_LEVELS: [(u8, u8, bool); {}] = [{}];",
        safe.len(),
        list(
            safe.iter()
                .map(|(a, b, c)| format!("({a}, {b}, {c})"))
                .collect()
        )
    );
    // Only a bus some entry routes to is opened; a declared bus no entry
    // uses has its pins idled by `driver_table_render` (`idle_comm_pins!`).
    let uart_used = r
        .motors
        .iter()
        .any(|m| m.driver.is_some_and(|e| e.route == Route::Uart));
    match r.driver_bus.as_ref().filter(|_| uart_used) {
        Some(b) => {
            let (desc, pins) = match &b.wiring {
                BusWiring::Resistor { tx, rx } => (
                    format!("tx {tx} rx {rx}"),
                    format!("$p.{}, $p.{rx}, $p.{tx}", b.periph),
                ),
                BusWiring::HalfDuplexTx(pin) => (
                    format!(
                        "half duplex on {pin} (TX){}",
                        if b.driven { ", driven at idle" } else { "" }
                    ),
                    format!("$p.{}, $p.{pin}", b.periph),
                ),
                BusWiring::HalfDuplexRx(pin) => (
                    format!("half duplex on {pin} (RX, TX/RX swapped)"),
                    format!("$p.{}, $p.{pin}", b.periph),
                ),
            };
            let _ = writeln!(
                s,
                "/// Driver bus, for the boot log.\n\
                 pub const DRIVER_BUS: &str = \"{} on {} {desc}\";\n\
                 /// Takes the driver bus peripheral and pins: (uart, rx, tx), or\n\
                 /// (uart, pin) for a single-wire bus.\n\
                 macro_rules! driver_uart {{ ($p:ident) => {{ ({pins}) }}; }}\npub(crate) use driver_uart;",
                b.name, b.periph
            );
        }
        None => {
            let _ = writeln!(
                s,
                "/// No driver bus.\n#[allow(dead_code)]\npub const DRIVER_BUS: &str = \"none\";"
            );
        }
    }
    let motors: Vec<String> = r
        .motors
        .iter()
        .map(|m| {
            if m.unused {
                return format!(
                    "crate::hal::MotorPins::unused($p.{}, {})",
                    m.enable.pin, m.enable.active_low
                );
            }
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

/// `step-output "precise-ring"` (`docs/motion.md`
/// "Precise-ring step output"): the board's DIR ports (A = 0, ascending) and per motor
/// its STEP set word on each STEP port ([`step_ports`] order, at most
/// [`crate::step_event_ring::MAX_STEP_PORTS`]) and (STEP port index, DIR
/// port index, DIR word forward, DIR word backward), all BSRR words; an
/// unused motor is all zero.
///
/// `mirrors`: the analyser mirrors as (motor, is DIR, pin name), the
/// entries [`step_mirror`] parses from the `stepper-mirror` spec (it
/// checks that the pins are free; slice 2 passes its list here). The
/// ring's words carry every mirror, so a precise-ring image needs no
/// other mirror table for its pins (K-765 review finding 3):
///
/// * a STEP mirror is set and reset in the motor's STEP events; unlike
///   [`step_mirror`]'s rule its pin may be on **any STEP port** of the
///   image (decision 7: X's STEP mirror on PA10, in Z's port-A word), not
///   on another port;
/// * a DIR mirror is on the motor's DIR port ([`step_mirror`]'s rule)
///   and follows DIR in the same write: its bit is in the DIR words
///   forward and backward, set or reset alike
///   ([`crate::step::with_mirror_bit`], as the G0 firmware composes
///   `board::DIR_MIRROR_BITS` today).
///
/// Rendered as `board::DIR_PORTS`, `board::RING_STEP_WORDS` and
/// `board::RING_BITS`. `Err` with no driven motor, more STEP ports than
/// a ring event holds, a mirror of an unknown or unused motor, a STEP
/// mirror off the STEP ports or a DIR mirror off the motor's DIR port.
pub fn precise_ring_bits(r: &Resources, mirrors: &[(usize, bool, &str)]) -> Result<String, String> {
    let RingWords {
        dir_ports,
        step_ports: ports,
        words,
        rows,
    } = precise_ring_words(r, mirrors)?;
    let words: Vec<String> = words
        .iter()
        .map(|v| {
            let w: Vec<String> = v.iter().map(|x| format!("{x:#010x}")).collect();
            format!("[{}]", w.join(", "))
        })
        .collect();
    let rows: Vec<String> = rows
        .iter()
        .map(|(si, di, f, b)| {
            if *f == 0 {
                "(0, 0, 0, 0)".to_string()
            } else {
                format!("({si}, {di}, {f:#010x}, {b:#010x})")
            }
        })
        .collect();
    Ok(format!(
        "/// precise-ring: GPIO ports carrying a DIR pin (A = 0).\npub const DIR_PORTS: [u8; {}] = {:?};\n\
         /// precise-ring per motor: its STEP set word on each STEP port (`STEP_PORTS` order, analyser STEP mirrors included); unused motor: 0.\n\
         pub const RING_STEP_WORDS: [[u32; {}]; {}] = [{}];\n\
         /// precise-ring per motor: (STEP port index, DIR port index, DIR word forward, DIR word backward; analyser DIR mirrors included); unused motor: 0.\n\
         pub const RING_BITS: [(u8, u8, u32, u32); {}] = [{}];\n",
        dir_ports.len(),
        dir_ports,
        ports.len(),
        words.len(),
        words.join(", "),
        rows.len(),
        rows.join(", ")
    ))
}

/// The precise-ring words of an image ([`precise_ring_bits`]' values, as
/// data): the board's DIR and STEP ports, per motor its STEP set word on
/// each STEP port and its row (STEP port index, DIR port index, DIR word
/// forward, DIR word backward).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RingWords {
    /// GPIO ports carrying a DIR pin of a driven motor (A = 0), ascending.
    pub dir_ports: Vec<u8>,
    /// GPIO ports carrying a STEP pin of a driven motor, ascending.
    pub step_ports: Vec<u8>,
    /// Per motor, its STEP set word per STEP port (0 for an unused one).
    pub words: Vec<Vec<u32>>,
    /// Per motor (STEP port index, DIR port index, forward, backward).
    pub rows: Vec<(usize, usize, u32, u32)>,
}

/// [`precise_ring_bits`]' words as data (the same checks).
pub fn precise_ring_words(
    r: &Resources,
    mirrors: &[(usize, bool, &str)],
) -> Result<RingWords, String> {
    let ports = step_ports(r);
    if ports.is_empty() {
        return Err("no driven motor: there is no step to play".to_string());
    }
    let max = crate::step_event_ring::MAX_STEP_PORTS;
    if ports.len() > max {
        return Err(format!(
            "precise-ring writes at most {max} STEP ports; STEP pins are on {} ports",
            ports.len()
        ));
    }
    let mut dir_ports: Vec<u8> = r
        .motors
        .iter()
        .filter(|m| !m.unused)
        .filter_map(|m| port_pin(&m.dir.pin).map(|(p, _)| p))
        .collect();
    dir_ports.sort_unstable();
    dir_ports.dedup();
    let mut words = vec![vec![0u32; ports.len()]; r.motors.len()];
    // Per motor (STEP port index, DIR port index, forward, backward).
    let mut rows = vec![(0usize, 0usize, 0u32, 0u32); r.motors.len()];
    for (mi, m) in r.motors.iter().enumerate() {
        if m.unused {
            continue;
        }
        let (Some((sp, sn)), Some((dp, dn))) = (port_pin(&m.step.pin), port_pin(&m.dir.pin)) else {
            return Err(format!("stepper {}: STEP or DIR is not a GPIO pin", m.name));
        };
        let si = ports.iter().position(|p| *p == sp).unwrap_or(0);
        let step: u32 = if m.step.active_low {
            1 << (u32::from(sn) + 16)
        } else {
            1 << sn
        };
        if let Some(w) = words.get_mut(mi).and_then(|v| v.get_mut(si)) {
            *w |= step;
        }
        let hi = 1u32 << dn;
        let lo = 1u32 << (u32::from(dn) + 16);
        // Forward is the DIR pin's inactive-low reading unless the board
        // marks DIR active low.
        let (fwd, rev) = if m.dir.active_low { (lo, hi) } else { (hi, lo) };
        let di = dir_ports.iter().position(|p| *p == dp).unwrap_or(0);
        if let Some(row) = rows.get_mut(mi) {
            *row = (si, di, fwd, rev);
        }
    }
    for (mi, is_dir, name) in mirrors {
        let what = if *is_dir { "DIR" } else { "STEP" };
        let m = r
            .motors
            .get(*mi)
            .ok_or_else(|| format!("{what} mirror `{name}`: no motor {mi}"))?;
        if m.unused {
            return Err(format!(
                "{what} mirror `{name}` of motor {mi} ({}): the motor is unused in this image",
                m.name
            ));
        }
        let (mp, mn) = port_pin(name).ok_or_else(|| format!("`{name}` is not a GPIO pin"))?;
        if *is_dir {
            let (dp, _) = port_pin(&m.dir.pin).ok_or("DIR not a GPIO pin")?;
            if mp != dp {
                return Err(format!(
                    "DIR mirror `{name}` of motor {mi} ({}): must be on that motor's DIR port \
                     (P{}, the port of DIR {})",
                    m.name,
                    char::from(b'A'.saturating_add(dp)),
                    m.dir.pin
                ));
            }
            if let Some(row) = rows.get_mut(*mi) {
                let b = mn.saturating_add(1);
                row.2 = crate::step::with_mirror_bit(row.2, b);
                row.3 = crate::step::with_mirror_bit(row.3, b);
            }
            continue;
        }
        let Some(k) = ports.iter().position(|p| *p == mp) else {
            let names: Vec<String> = ports
                .iter()
                .map(|p| format!("P{}", char::from(b'A'.wrapping_add(*p))))
                .collect();
            return Err(format!(
                "STEP mirror `{name}` of motor {mi} ({}): must be on a STEP port of this image ({})",
                m.name,
                names.join(", ")
            ));
        };
        // The mirror copies the STEP level: active with the motor's STEP.
        let bit = if m.step.active_low {
            1 << (u32::from(mn) + 16)
        } else {
            1 << mn
        };
        if let Some(w) = words.get_mut(*mi).and_then(|v| v.get_mut(k)) {
            *w |= bit;
        }
    }
    Ok(RingWords {
        dir_ports,
        step_ports: ports,
        words,
        rows,
    })
}

/// The timers a `step-output "precise-dma"` image takes (STM32H7): added to the family's
/// reserved timers, so no `pwm=` or LED chain may claim them
/// (`kiseki_board::timers::PRECISE_DMA_TIMERS`).
pub const PRECISE_DMA_TIMERS: [(u8, &str); 2] = kiseki_board::timers::PRECISE_DMA_TIMERS;

/// `step-output "precise-dma"`: refuses a board whose hardware PWM
/// channels or LED chain name a timer of [`PRECISE_DMA_TIMERS`] (the
/// check `cargo fw` runs before cargo; `build.rs` adds them to the
/// reserved timers, with the same effect).
pub fn precise_dma_timers(r: &Resources) -> Result<(), String> {
    let taken = |t: u8| PRECISE_DMA_TIMERS.iter().find(|(n, _)| *n == t);
    for (i, p) in r.hw_pwm.iter().enumerate() {
        if let Some(p) = p
            && let Some((_, what)) = taken(p.timer)
        {
            return Err(format!(
                "pwm-output {i}: TIM{}_CH{}: TIM{} is this firmware's {what}; leave `pwm=` out (software PWM) or build with another step output",
                p.timer, p.channel, p.timer
            ));
        }
    }
    for n in &r.neopixels {
        if let Some((_, what)) = taken(n.timer) {
            return Err(format!(
                "neopixel `{}`: TIM{}: this firmware's {what}; build without the chain (neopixel \"off\") or with another step output",
                n.name, n.timer
            ));
        }
    }
    Ok(())
}

/// `step-output "precise-dma"`: one playback ring per GPIO port that carries a STEP or DIR
/// pin of a driven motor, numbered in order of first use (motor order,
/// STEP before DIR: the Sovol Zero's rings are E, D, A, as the
/// simulator's), at most [`crate::step_ring::MAX_RINGS`]. Rendered as
/// `DMA_RING_PORTS` (each ring's port, A = 0) and `DMA_PINS` (per motor:
/// STEP ring, pin, active low, DIR ring, pin, active low; `None` for an
/// unused motor). Forward is the DIR pin's inactive level reading high
/// unless the board marks DIR active low, as `precise_ring_bits`.
pub fn precise_dma(r: &Resources) -> Result<String, String> {
    let mut ports: Vec<u8> = Vec::new();
    let mut ring = |p: u8| -> u8 {
        match ports.iter().position(|x| *x == p) {
            Some(i) => i as u8,
            None => {
                ports.push(p);
                ports.len().saturating_sub(1) as u8
            }
        }
    };
    let mut rows = Vec::new();
    for m in &r.motors {
        if m.unused {
            rows.push("None".to_string());
            continue;
        }
        let (Some((sp, sn)), Some((dp, dn))) = (port_pin(&m.step.pin), port_pin(&m.dir.pin)) else {
            return Err(format!("stepper {}: STEP or DIR is not a GPIO pin", m.name));
        };
        let (sr, dr) = (ring(sp), ring(dp));
        rows.push(format!(
            "Some(({sr}, {sn}, {}, {dr}, {dn}, {}))",
            m.step.active_low, m.dir.active_low
        ));
    }
    if ports.is_empty() {
        return Err("no driven motor: there is no step to play".to_string());
    }
    if ports.len() > crate::step_ring::MAX_RINGS {
        let names: Vec<String> = ports
            .iter()
            .map(|p| format!("P{}", char::from(b'A'.wrapping_add(*p))))
            .collect();
        return Err(format!(
            "the STEP and DIR pins of the driven motors are on {} GPIO ports ({}): precise-dma plays at most {} (one pacing request per port)",
            ports.len(),
            names.join(", "),
            crate::step_ring::MAX_RINGS
        ));
    }
    Ok(format!(
        "/// precise-dma: each playback ring's GPIO port (A = 0), in order of first use.\npub const DMA_RING_PORTS: [u8; {}] = {:?};\n\
         /// precise-dma: one motor's (STEP ring, pin, active low, DIR ring, pin, active low).\n\
         pub type DmaPin = (u8, u8, bool, u8, u8, bool);\n\
         /// precise-dma per motor; `None`: unused.\n\
         pub const DMA_PINS: [Option<DmaPin>; {}] = [{}];\n",
        ports.len(),
        ports,
        rows.len(),
        rows.join(", ")
    ))
}

/// Whether any driven motor has its DIR pin on another GPIO port than its
/// STEP pin (its DIR on another precise-dma ring: the renderer's
/// [`crate::step_ring::SKEW`] applies, and the reversal rule,
/// [`crate::step_ring::reversal_limit`], takes the cross-port value).
pub fn precise_dma_cross_port(r: &Resources) -> bool {
    r.motors.iter().filter(|m| !m.unused).any(|m| {
        match (port_pin(&m.step.pin), port_pin(&m.dir.pin)) {
            (Some((sp, _)), Some((dp, _))) => sp != dp,
            _ => false,
        }
    })
}

/// The analyser mirror pins (build option `step-mirror`: a printer
/// config's `stepper-mirror` node, or `--set step-mirror=...`):
/// `<marker>,<motor 0>,<motor 1>,...` with MCU pin names. The marker
/// toggles at each output frame (timed) or motion tick (burst); `-` is no
/// marker. A motor's entry is `-` (none), `<step>`, `<step>/<dir>` or
/// `-/<dir>`: a STEP mirror copies that motor's STEP level in the same
/// BSRR write, so it must be on the motor's STEP port; a DIR mirror copies
/// its DIR level in the DIR write, on the motor's DIR port. Motors past
/// the list have none. Every pin must be free: not used on-board, not a
/// resource of this build, not in `taken` (status LED, eddy probe bus),
/// listed once; an input slot on one becomes unavailable (index kept).
/// Rendered as `board::MIRROR_MARKER` (`Option<(port, pin)>`),
/// `board::MIRROR_BITS` and `board::DIR_MIRROR_BITS` (per motor: the
/// mirror's pin number + 1 on the STEP or DIR port, 0 none),
/// `board::MIRROR_PAIRS` (per `STEP_PORTS` entry, the (STEP pin, mirror
/// pin) pairs on that port) and `board::MIRROR_OUTPUTS` (every motor
/// mirror as (port, mirror pin, followed pin's port, followed pin)).
pub fn step_mirror(
    device: &kiseki_board::Device<'_>,
    r: &mut Resources,
    spec: &str,
    taken: &[&str],
) -> Result<String, String> {
    step_mirror_with(device, r, spec, taken, false).map(|(s, _)| s)
}

/// One parsed analyser mirror of a motor: (motor, is DIR, MCU pin).
pub type MirrorPin = (usize, bool, String);

/// [`step_mirror`], and the parsed motor mirrors ([`MirrorPin`]), the
/// list [`precise_ring_bits`] takes. `any_step_port`
/// (`step-output "precise-ring"` images only,
/// `docs/config.md` "Analyser mirror pins"): a STEP
/// mirror may be on **any STEP port of the image**, not only its motor's (the ring's events carry a word per
/// STEP port, so the mirror is set in that port's word of the motor's
/// events). Such a mirror has no `MIRROR_BITS` entry and no
/// `MIRROR_PAIRS` pair (both name pins of the motor's own STEP port, for
/// the outputs that write one port per motor).
pub fn step_mirror_with(
    device: &kiseki_board::Device<'_>,
    r: &mut Resources,
    spec: &str,
    taken: &[&str],
    any_step_port: bool,
) -> Result<(String, Vec<MirrorPin>), String> {
    let tokens: Vec<&str> = spec.split(',').map(str::trim).collect();
    if tokens.iter().any(|t| t.is_empty()) {
        return Err(
            "expected <marker>,<motor 0>[,<motor 1>...] (`-` for none, `<step>/<dir>` for a DIR mirror); an entry is empty"
                .into(),
        );
    }
    let mirrors = tokens.len().saturating_sub(1);
    if mirrors > r.motors.len() {
        return Err(format!(
            "{mirrors} motor entries for {} motors",
            r.motors.len()
        ));
    }
    // (motor index or None for the marker, is DIR, pin name)
    let mut named: Vec<(Option<usize>, bool, &str)> = Vec::new();
    if let Some(t) = tokens.first().filter(|t| **t != "-") {
        named.push((None, false, t));
    }
    for (mi, t) in tokens.iter().skip(1).enumerate() {
        let (step, dir) = match t.split_once('/') {
            Some((s, d)) => (s.trim(), Some(d.trim())),
            None => (*t, None),
        };
        if step != "-" {
            named.push((Some(mi), false, step));
        }
        match dir {
            Some("-") | None => {}
            Some(d) => named.push((Some(mi), true, d)),
        }
        if step == "-" && matches!(dir, Some("-")) {
            return Err(format!("entry `{t}` of motor {mi}: write `-`"));
        }
    }
    if named.is_empty() {
        return Err("no mirror pin and no marker".into());
    }
    let used = used_pins(r, taken);
    let mut seen: Vec<&str> = Vec::new();
    let mut pp = Vec::new();
    for (_, _, n) in &named {
        let pin = Pin::parse(n).ok_or_else(|| format!("`{n}` is not an MCU pin"))?;
        if device.reserved_pins.contains(&pin) || used.iter().any(|u| u == pin.as_str()) {
            return Err(format!("`{n}` is used by the board or this build"));
        }
        if seen.contains(n) {
            return Err(format!("`{n}` listed twice"));
        }
        seen.push(n);
        pp.push(port_pin(pin.as_str()).ok_or_else(|| format!("`{n}` is not a GPIO pin"))?);
    }
    let ports = step_ports(r);
    let mut marker = None;
    let mut bits = vec![0u8; r.motors.len()];
    let mut dir_bits = vec![0u8; r.motors.len()];
    let mut pairs: Vec<Vec<String>> = vec![Vec::new(); ports.len()];
    let mut outputs = Vec::new();
    let mut parsed = Vec::new();
    for ((motor, is_dir, name), (port, n)) in named.iter().zip(&pp) {
        let Some(mi) = *motor else {
            marker = Some((*port, *n));
            continue;
        };
        let m = r.motors.get(mi).ok_or("motor index")?;
        let (what, sig) = if *is_dir {
            ("DIR", &m.dir)
        } else {
            ("STEP", &m.step)
        };
        let (sp, spin) = port_pin(&sig.pin).ok_or("STEP or DIR not a GPIO pin")?;
        if m.unused {
            return Err(format!(
                "{what} mirror `{name}` of motor {mi} ({}): the motor is unused in this image",
                m.name
            ));
        }
        parsed.push((mi, *is_dir, name.to_string()));
        if !*is_dir && sp != *port && any_step_port {
            // precise-ring: in another STEP port's word of the motor's
            // events (`precise_ring_bits`).
            if !ports.contains(port) {
                let names: Vec<String> = ports
                    .iter()
                    .map(|p| format!("P{}", char::from(b'A'.wrapping_add(*p))))
                    .collect();
                return Err(format!(
                    "STEP mirror `{name}` of motor {mi} ({}): must be on a STEP port of this image ({})",
                    m.name,
                    names.join(", ")
                ));
            }
            outputs.push(format!("({port}, {n}, {sp}, {spin})"));
            continue;
        }
        if sp != *port {
            return Err(format!(
                "{what} mirror `{name}` of motor {mi} ({}): must be on that motor's {what} port \
                 (P{}, the port of {} {})",
                m.name,
                char::from(b'A'.saturating_add(sp)),
                what,
                sig.pin
            ));
        }
        let slot = if *is_dir { &mut dir_bits } else { &mut bits };
        if let Some(b) = slot.get_mut(mi) {
            *b = n.saturating_add(1);
        }
        if !*is_dir {
            let pi = ports
                .iter()
                .position(|p| *p == sp)
                .ok_or("STEP port not in the STEP port list")?;
            if let Some(v) = pairs.get_mut(pi) {
                v.push(format!("({spin}, {n})"));
            }
        }
        outputs.push(format!("({port}, {n}, {sp}, {spin})"));
    }
    for i in r.inputs.iter_mut() {
        if seen.contains(&i.pin.as_str()) {
            i.available = false;
        }
    }
    let marker = match marker {
        Some((p, n)) => format!("Some(({p}, {n}))"),
        None => "None".into(),
    };
    let pairs = pairs
        .iter()
        .map(|v| format!("&[{}]", v.join(", ")))
        .collect::<Vec<_>>()
        .join(", ");
    let s = format!(
        "/// Analyser marker pin (port, pin): toggled per output frame (timed) or motion tick (burst).\npub const MIRROR_MARKER: Option<(u8, u8)> = {marker};\n\
         /// Analyser STEP mirror per motor: pin number + 1 on the motor's STEP port (0: none, or a precise-ring mirror on another STEP port).\n#[allow(dead_code)]\npub const MIRROR_BITS: [u8; {}] = {:?};\n\
         /// Analyser DIR mirror per motor: pin number + 1 on the motor's DIR port (0: none).\n#[allow(dead_code)]\npub const DIR_MIRROR_BITS: [u8; {}] = {:?};\n\
         /// Analyser STEP mirrors per STEP port (`STEP_PORTS` order) as (STEP pin, mirror pin) on that port.\n#[allow(dead_code)]\npub const MIRROR_PAIRS: [&[(u8, u8)]; STEP_PORTS.len()] = [{pairs}];\n\
         /// Every analyser STEP and DIR mirror as (port, mirror pin, followed pin's port, followed pin).\npub const MIRROR_OUTPUTS: [(u8, u8, u8, u8); {}] = [{}];\n",
        bits.len(),
        bits,
        dir_bits.len(),
        dir_bits,
        outputs.len(),
        outputs.join(", ")
    );
    Ok((s, parsed))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::chip::Family;
    use kiseki_board::{Board, DeviceChoices};

    fn rp_board(id: &str) -> Board {
        let p = format!(
            "{}/../../configs/boards/{id}.board.kdl",
            env!("CARGO_MANIFEST_DIR")
        );
        Board::load(&p).unwrap()
    }

    /// [`rp2040_safe_words`] with the board's first link.
    fn default_link_words(b: &Board) -> Result<SafeWords, String> {
        rp2040_safe_words(&b.resolve(&Default::default()).unwrap())
    }

    /// The tables of `id` with the build options `opts` and [`rtd_bus`].
    fn with_rtd(
        id: &str,
        family: Family,
        unused: &[&str],
        opts: &[(kiseki_board::build_options::OptionKey, &str)],
    ) -> Result<Resources, String> {
        use kiseki_board::build_options::{BuildOptions, OptionKey};
        let b = rp_board(id);
        let mut o = BuildOptions::empty();
        for (k, v) in opts {
            o.set(*k, *v);
        }
        if !unused.is_empty() {
            o.set(OptionKey::UnusedMotors, unused.join(","));
        }
        let mut r = resources(&b.resolve(&DeviceChoices::default()).unwrap(), &[], None)?;
        park_motors(&mut r, unused)?;
        rtd_bus(&b, &mut r, &o, family, &["PC13"])?;
        Ok(r)
    }

    /// An image reads the thermistors its options name, then the
    /// converters; their chip selects are high from the boot's first step
    /// and in no level a fault forces.
    #[test]
    fn rtd_bus_selects_the_channels_and_holds_the_chip_selects() {
        use kiseki_board::build_options::OptionKey::{Rtd, RtdBus, Thermistors};
        let r = with_rtd(
            "btt-octopus-v1.1-f446",
            Family::F4,
            &[],
            &[
                (RtdBus, "@PB3,@PB4,@PB5"),
                (Rtd, "@PA15=3w50,@PE8=2w60"),
                (Thermistors, "T1,T3"),
            ],
        )
        .unwrap();
        let names: Vec<&str> = r.adc.iter().map(|a| a.0.as_str()).collect();
        assert_eq!(names, ["T1", "T3"]);
        let s = rtd_render(r.rtd.as_ref(), r.adc.len());
        assert!(s.contains("CHANNEL_COUNT: usize = 4;"), "{s}");
        assert!(s.contains("three_wire: true, hz_50: true"), "{s}");
        assert!(s.contains("three_wire: false, hz_50: false"), "{s}");
        let s = rtd_pins_render(&r);
        assert!(
            s.contains("RTD_CS_EARLY: [(u8, u8); 2] = [(0, 15), (4, 8)];"),
            "{s}"
        );
        // Without one nothing changes: every thermistor, no early pin.
        let plain = with_rtd("btt-octopus-v1.1-f446", Family::F4, &[], &[]).unwrap();
        assert_eq!(plain.adc.len(), 5);
        assert!(rtd_render(None, 5).contains("CHANNEL_COUNT: usize = 5;"));
        assert!(rtd_pins_render(&plain).contains("[(u8, u8); 0] = [];"));
    }

    /// On the sockets' wires of an Octopus without a motor in use, each
    /// socket's own chip select is held high, by the line's idle level.
    #[test]
    fn rtd_bus_on_socket_wires_holds_the_sockets_lines_high() {
        use kiseki_board::build_options::{CommPinIdle, OptionKey};
        let opts = [
            (OptionKey::RtdBus, "SPI1-BUS"),
            (OptionKey::Rtd, "@PA15=2w50"),
            (OptionKey::Thermistors, "none"),
        ];
        let id = "btt-octopus-v1.1-f446";
        let b = rp_board(id);
        let all: Vec<&str> = b.steppers().map(|(r, _)| r.name.as_str()).collect();
        let r = with_rtd(id, Family::F4, &all, &opts).unwrap();
        assert!(r.adc.is_empty());
        let lines: Vec<&str> = r
            .motors
            .iter()
            .filter_map(|m| m.comm_pin.as_deref())
            .collect();
        assert_eq!(lines.len(), 8);
        assert!(r.motors.iter().all(|m| m.comm_idle == CommPinIdle::High));
        let bus = r.rtd.as_ref().unwrap();
        assert!(lines.iter().all(|l| bus.chip_selects().any(|c| c == *l)));
        let s = rtd_pins_render(&r);
        assert!(s.contains("RTD_CS_EARLY: [(u8, u8); 9]"), "{s}");
        // One motor left in use: refused.
        let e = with_rtd(id, Family::F4, &all[1..], &opts).unwrap_err();
        assert!(e.contains(all[0]), "{e}");
    }

    /// A pin another part of the image drives is refused, and the F103's
    /// debug pins are.
    #[test]
    fn rtd_bus_refuses_taken_pins() {
        use kiseki_board::build_options::OptionKey::{I2cBus, Rtd, RtdBus, Thermistors};
        let base = |cs: &'static str| [(RtdBus, "SPI1-BUS"), (Rtd, cs), (Thermistors, "none")];
        let ebb = |o: &[_]| with_rtd("btt-ebb36-v1.2", Family::G0, &[], o);
        ebb(&base("PT100=2w50")).unwrap();
        let mut i2c = base("@PB3=2w50").to_vec();
        i2c.push((I2cBus, "@PB3,@PB4"));
        for o in [base("@PC13=2w50").to_vec(), i2c] {
            let e = ebb(&o).unwrap_err();
            assert!(e.contains("also used"), "{e}");
        }
        let o = [
            (RtdBus, "@PB3,@PB4,@PB5"),
            (Rtd, "@PA14=2w50"),
            (Thermistors, "none"),
        ];
        let e = with_rtd("sovol-sv08-main", Family::F1, &[], &o).unwrap_err();
        assert!(e.contains("PA14"), "{e}");
    }

    /// The SHT36's converter on GPIO wires, with the LIS2DW12 beside it held
    /// off; none of the chip selects is a level a fault forces.
    #[test]
    fn rp2040_rtd_of_the_sht36_v3() {
        use kiseki_board::build_options::{BuildOptions, OptionKey};
        let b = rp_board("mellow-fly-sht36-v3");
        let safe = default_link_words(&b).unwrap();
        let mut o = BuildOptions::empty();
        assert_eq!(rp2040_spi(&b, &o, safe).unwrap(), Rp2040Spi::default());
        o.set(OptionKey::RtdBus, "SPI0-BUS");
        o.set(OptionKey::Rtd, "PT100=4w50");
        o.set(OptionKey::Thermistors, "TH1");
        let r = rp2040_spi(&b, &o, safe).unwrap();
        let idle = &r.rtd.as_ref().unwrap().idle_cs;
        assert_eq!(idle, &[("LIS2DW".to_string(), "GPIO12".to_string())]);
        assert_eq!(r.cs_mask, bits(&[12, 17]));
        assert_eq!(r.bus_mask, bits(&[2, 3, 4]));
        assert_eq!(r.cs_mask & (safe.high | safe.low | r.bus_mask), 0);
        o.set(OptionKey::StepMirror, "GPIO4");
        assert!(rp2040_spi(&b, &o, safe).unwrap_err().contains("also used"));
    }

    /// The SHT36's accelerometer alone and with the converter: both chip
    /// selects are high from the boot code on in either image, one owner
    /// takes each, and a bus nothing reads is refused.
    #[test]
    fn rp2040_accelerometer_of_the_sht36_v3() {
        use kiseki_board::build_options::{BuildOptions, OptionKey};
        let b = rp_board("mellow-fly-sht36-v3");
        let safe = default_link_words(&b).unwrap();
        let mut o = BuildOptions::empty();
        o.set(OptionKey::SpiBus, "SPI0-BUS");
        let e = rp2040_spi(&b, &o, safe).unwrap_err();
        assert!(e.contains("has no SPI bus but one"), "{e}");
        o.set(OptionKey::Accelerometer, "LIS2DW");
        let r = rp2040_spi(&b, &o, safe).unwrap();
        assert_eq!((r.cs_mask, r.bus_mask), (bits(&[12, 17]), bits(&[2, 3, 4])));
        let a = r.accel.unwrap();
        assert!(!a.shared && a.periph.is_none());
        assert_eq!(a.idle, ["GPIO17"], "the MAX31865");
        let s = accelerometer_render(&a, false);
        for (pin, level) in [(12, "High"), (17, "High"), (2, "High"), (3, "Low")] {
            let open = format!("Output::new($p.PIN_{pin}, embassy_rp::gpio::Level::{level})");
            assert_eq!(s.matches(&open).count(), 1, "{open}: {s}");
        }

        let mut o = BuildOptions::empty();
        o.set(OptionKey::Accelerometer, "LIS2DW");
        let e = rp2040_spi(&b, &o, safe).unwrap_err();
        assert!(e.contains("does not open"), "{e}");
        o.set(OptionKey::RtdBus, "SPI0-BUS");
        o.set(OptionKey::Rtd, "PT100=4w50");
        o.set(OptionKey::Thermistors, "none");
        let r = rp2040_spi(&b, &o, safe).unwrap();
        assert_eq!((r.cs_mask, r.bus_mask), (bits(&[12, 17]), bits(&[2, 3, 4])));
        let a = r.accel.as_ref().unwrap();
        assert!(a.shared && a.idle.is_empty());
        let s = rp2040_rtd_pins_render(r.rtd.as_ref()) + &accelerometer_render(a, false);
        for pin in [2, 3, 4, 12, 17] {
            assert_eq!(s.matches(&format!("$p.PIN_{pin},")).count(), 1, "{s}");
        }
    }

    /// A converter wired on beside the EBB36's ADXL345: the accelerometer
    /// leaves its SPI2 for the converters' master, both chip selects are
    /// early ones, and `spi-bus` stays free.
    #[test]
    fn a_converter_on_the_ebb36s_accelerometer_wires() {
        use kiseki_board::build_options::OptionKey;
        let id = "btt-ebb36-v1.2";
        let opts = [
            (OptionKey::RtdBus, "SPI2-BUS"),
            (OptionKey::Rtd, "@PB3=2w50"),
            (OptionKey::Thermistors, "none"),
            (OptionKey::Accelerometer, "ADXL345"),
        ];
        let b = rp_board(id);
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = with_rtd(id, Family::G0, &[], &opts).unwrap();
        assert!(accelerometer_on_rtd_bus(&r));
        let named = spi_bus_accelerometer(&b, &r, None, Some("ADXL345"));
        assert_eq!(named, Ok(Some("ADXL345".to_string())));
        let a = accelerometer(&d, "ADXL345", &mut r, Family::G0).unwrap();
        assert!(a.shared && a.periph.is_none());
        let s = accelerometer_render(&a, false);
        assert!(s.contains("macro_rules! accel_cs") && s.contains("$p.PB12"));
        assert!(!s.contains("AccelParts") && !s.contains("DMA"), "{s}");
        let s = rtd_pins_render(&r);
        assert!(s.contains("RTD_CS_EARLY: [(u8, u8); 2]"), "{s}");
        assert!(!s.contains("$p.PB12"), "one owner: {s}");
        // The H7 has no accelerometer task, shared wires or not.
        assert!(accelerometer(&d, "ADXL345", &mut r, Family::H7).is_err());
    }

    /// With the CAN link CAN TX rests high, and nothing else changes.
    #[test]
    fn rp2040_safe_words_hold_can_tx_high() {
        let b = rp_board("mellow-fly-sht36-v3");
        let usb = default_link_words(&b).unwrap();
        assert_eq!((usb.high | usb.low) & bits(&[0, 1]), 0);
        let can = kiseki_board::DeviceChoices {
            link: Some("can".into()),
            ..Default::default()
        };
        let can = rp2040_safe_words(&b.resolve(&can).unwrap()).unwrap();
        assert_eq!(can.high, usb.high | bits(&[0]));
        assert_eq!(can.low, usb.low);
    }

    fn bits(pins: &[u8]) -> u32 {
        pins.iter().fold(0, |w, n| w | 1 << n)
    }

    #[test]
    fn rp2040_safe_words_of_the_skr_pico() {
        let w = default_link_words(&rp_board("btt-skr-pico-v1.0")).unwrap();
        // ENABLE X/Y/Z/E (active low): high.
        assert_eq!(w.high, bits(&[12, 7, 2, 15]));
        // STEP X/Y/Z/E, HB, HE, FAN1-3, RGB: low.
        assert_eq!(w.low, bits(&[11, 6, 19, 14, 21, 23, 17, 18, 20, 24]));
        // DIR, the driver UART, inputs and thermistors are not driven.
        for n in [10, 5, 28, 13, 8, 9, 4, 3, 25, 16, 22, 26, 27, 0, 1, 29] {
            assert_eq!((w.high | w.low) & 1 << n, 0, "GPIO{n}");
        }
    }

    /// The LED chain of each RP2040 board: the SKR Pico's RGB on GPIO24,
    /// held low by the safe words; none on the Eddy USB.
    #[test]
    fn rp2040_neopixel_per_board() {
        let b = rp_board("btt-skr-pico-v1.0");
        let (chain, warn) = rp2040_neopixel(&b).unwrap();
        assert_eq!(chain, Some(("RGB".to_string(), 24)));
        assert!(warn.is_empty());
        let w = default_link_words(&b).unwrap();
        assert_ne!(w.low & 1 << 24, 0);
        assert_eq!(w.high & 1 << 24, 0);
        let (chain, warn) = rp2040_neopixel(&rp_board("btt-eddy-usb")).unwrap();
        assert_eq!(chain, None);
        assert!(warn.is_empty());
    }

    /// The SKR Pico's motor table against its board file: X, Y, Z, E in
    /// file order, pins and polarities, TMC2209 addresses 0, 2, 1, 3 on
    /// UART1 (GPIO8 TX, GPIO9 RX).
    #[test]
    fn rp2040_motors_of_the_skr_pico() {
        let b = rp_board("btt-skr-pico-v1.0");
        let (m, bus) = rp2040_motors(&b, &[]).unwrap();
        let rows: Vec<_> = m
            .iter()
            .map(|m| {
                (
                    m.name.as_str(),
                    m.step,
                    m.dir,
                    m.enable,
                    m.driver_address,
                    m.unused,
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("X", (11, false), (10, false), (12, true), Some(0), false),
                ("Y", (6, false), (5, false), (7, true), Some(2), false),
                ("Z", (19, false), (28, false), (2, true), Some(1), false),
                ("E", (14, false), (13, false), (15, true), Some(3), false),
            ]
        );
        assert_eq!(
            bus,
            Some(Rp2040Drivers::Uart(Rp2040DriverBus {
                name: "TMC-UART-BUS".into(),
                block: 1,
                tx: 8,
                rx: 9
            }))
        );
        // Every STEP and ENABLE is in the boot code's safe masks.
        let w = default_link_words(&b).unwrap();
        for x in &m {
            assert_ne!(w.low & 1 << x.step.0, 0, "{} STEP", x.name);
            assert_ne!(w.high & 1 << x.enable.0, 0, "{} ENABLE", x.name);
        }
        // The Eddy has none, and no bus.
        assert_eq!(
            rp2040_motors(&rp_board("btt-eddy-usb"), &[]).unwrap(),
            (vec![], None)
        );
    }

    #[test]
    fn rp2040_motors_unused_and_refusals() {
        let b = rp_board("btt-skr-pico-v1.0");
        let (m, bus) = rp2040_motors(&b, &["E", "Y"]).unwrap();
        assert!(m[3].unused && m[1].unused && !m[0].unused && !m[2].unused);
        assert_eq!((m[3].driver_address, m[1].driver_address), (None, None));
        assert!(bus.is_some());
        // Every motor unused: no bus to open.
        let (_, bus) = rp2040_motors(&b, &["X", "Y", "Z", "E"]).unwrap();
        assert_eq!(bus, None);
        let e = rp2040_motors(&b, &["Q"]).unwrap_err();
        assert!(
            e.contains("no stepper `Q`") && e.contains("X, Y, Z, E"),
            "{e}"
        );
        // Bus wiring the RP2040 image does not drive.
        let src = std::fs::read_to_string(format!(
            "{}/../../configs/boards/btt-skr-pico-v1.0.board.kdl",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        for (from, to, want) in [
            ("tx=\"GPIO8\"", "tx=\"GPIO0\"", "is not UART1 TX"),
            ("rx=\"GPIO9\"", "rx=\"GPIO1\"", "is not UART1 RX"),
            (
                "peripheral=\"UART1\"",
                "peripheral=\"UART0\"",
                "is not UART0 TX",
            ),
            (
                "mode \"single-wire-resistor\"",
                "mode \"single-wire\"",
                "needs exactly one pin",
            ),
            ("address=3", "address=1", "already used by `Z`"),
        ] {
            let text = src.replacen(from, to, 1);
            assert_ne!(text, src, "{from}");
            let p = std::env::temp_dir().join(format!(
                "kiseki-rp2040-motors-{}-{}.board.kdl",
                std::process::id(),
                want.len()
            ));
            std::fs::write(&p, text).unwrap();
            let r = Board::load(&p)
                .map_err(|e| e.to_string())
                .and_then(|b| rp2040_motors(&b, &[]).map(|_| ()));
            let _ = std::fs::remove_file(&p);
            let e = r.unwrap_err();
            assert!(e.contains(want), "{from} -> {to}: {e}");
        }
    }

    /// The SHT36 V3's extruder: a TMC2209 at address 0 on a line of its
    /// own, GPIO15, which is no UART pin.
    #[test]
    fn rp2040_motors_of_the_sht36_v3() {
        const ID: &str = "mellow-fly-sht36-v3";
        let b = rp_board(ID);
        let (m, bus) = rp2040_motors(&b, &[]).unwrap();
        assert_eq!(
            m,
            [Rp2040Motor {
                name: "E".into(),
                step: (7, false),
                dir: (6, false),
                enable: (14, true),
                driver_address: Some(0),
                unused: false,
            }]
        );
        assert_eq!(bus, Some(Rp2040Drivers::Line(15)));
        assert_eq!(bus.unwrap().pins(), 1 << 15);
        let w = default_link_words(&b).unwrap();
        assert_eq!(w.high, 1 << 14);
        assert_ne!(w.low & 1 << 7, 0);
        // The line belongs to the PIO: no input slot, no mirror, no gate.
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        assert!(rp2040_inputs(&d, 0).unwrap().iter().all(|i| i.pin != 15));
        assert!(d.reserved_pins.iter().any(|p| p.as_str() == "GPIO15"));
        // A UART pin works as well: the PIO reaches every GPIO.
        let line = |to: &str| {
            let b = rp_board_with(ID, "comm-pin \"GPIO15\" address=0", to);
            rp2040_motors(&b, &[])
        };
        let (m, bus) = line("comm-pin \"GPIO8\" address=3").unwrap();
        assert_eq!(m[0].driver_address, Some(3));
        assert_eq!(bus, Some(Rp2040Drivers::Line(8)));
        let e = line("comm-pin \"GPIO15\" address=0 idle=\"driven\"").unwrap_err();
        assert!(e.contains("not built for the RP2040"), "{e}");
    }

    /// Two ways to the drivers on one board: refused, naming both, unless
    /// one of the motors is left unused.
    #[test]
    fn rp2040_one_driver_bus_or_line() {
        let b = skr_pico_with(
            "uart-bus \"TMC-UART-BUS\" address=3",
            "comm-pin \"GPIO29\" address=3",
        );
        let e = rp2040_motors(&b, &[]).unwrap_err();
        assert!(
            e.contains(
                "stepper `E`: drivers on two buses (uart-bus `TMC-UART-BUS`, comm-pin GPIO29)"
            ),
            "{e}"
        );
        let (_, bus) = rp2040_motors(&b, &["E"]).unwrap();
        assert!(matches!(bus, Some(Rp2040Drivers::Uart(_))));
        let (_, bus) = rp2040_motors(&b, &["X", "Y", "Z"]).unwrap();
        assert_eq!(bus, Some(Rp2040Drivers::Line(29)));
    }

    #[test]
    fn rp2040_pio1_state_machines() {
        let ok = |p, b, c, l| rp2040_pio_check(false, p, b, 4, c, l).is_ok();
        // Burst: mirrors on SIO, no pulse counter.
        assert!(ok(false, true, 3, Some(15)));
        // precise-pio without a line: as many mirrors as before.
        assert!(ok(true, false, 3, None) && !ok(true, false, 4, None));
        assert!(ok(true, true, 2, None) && !ok(true, true, 3, None));
        // With one: a mirror less, no bench image.
        assert!(ok(true, false, 2, Some(15)));
        let e = rp2040_pio_check(false, true, false, 1, 3, Some(15)).unwrap_err();
        assert!(
            e.contains("2 free") && e.contains("driver line on GPIO15"),
            "{e}"
        );
        let e = rp2040_pio_check(false, true, true, 1, 0, Some(15)).unwrap_err();
        assert!(
            e.contains("bench-stream") && e.contains("driver line on GPIO15"),
            "{e}"
        );
    }

    /// With a CAN link PIO1 is the controller's: precise-pio has the
    /// driver line beside at most three motors, no mirrors, no counter;
    /// burst needs no state machine of its own.
    #[test]
    fn rp2040_pio_blocks_beside_can() {
        let c = |p, b, m, c, l| rp2040_pio_check(true, p, b, m, c, l);
        for m in 1..=3 {
            assert!(c(true, false, m, 0, Some(15)).is_ok());
        }
        assert!(c(true, false, 4, 0, None).is_ok());
        assert!(c(false, true, 4, 3, Some(15)).is_ok());
        let e = c(true, false, 4, 0, Some(15)).unwrap_err();
        assert!(e.contains("4 motors") && e.contains("GPIO15"), "{e}");
        let e = c(true, false, 1, 1, None).unwrap_err();
        assert!(e.contains("step-mirror") && e.contains("CAN"), "{e}");
        let e = c(true, true, 1, 0, None).unwrap_err();
        assert!(e.contains("bench-stream") && e.contains("CAN"), "{e}");
    }

    /// A driver this image cannot drive refuses the build only while its
    /// motor is in use: left unused, the motor is an inert slot (ENABLE
    /// and STEP in the safe words, no driver entry, no bus).
    #[test]
    fn rp2040_unused_motor_lets_any_driver_through() {
        const LINE: &str = "comm-pin \"GPIO15\" address=0\n        sense-ohm 0.11";
        const ID: &str = "mellow-fly-sht36-v3";
        let spi = |b: &str| rp_board_with(ID, &format!("\"tmc2209\" {{\n        {LINE}"), b);
        let boards = [
            rp_board(ID),
            spi(
                "\"tmc5160\" {\n        spi-bus \"SPI0-BUS\" cs=\"GPIO15\"\n        sense-ohm 0.11",
            ),
            spi("\"socket\" {\n        comm-pin \"GPIO15\""),
        ];
        for (i, b) in boards.iter().enumerate() {
            let (m, bus) = rp2040_motors(b, &["E"]).unwrap();
            assert_eq!(bus, None);
            assert_eq!(
                m,
                [Rp2040Motor {
                    name: "E".into(),
                    step: (7, false),
                    dir: (6, false),
                    enable: (14, true),
                    driver_address: None,
                    unused: true,
                }]
            );
            let w = default_link_words(b).unwrap();
            assert_eq!(w.high, 1 << 14, "ENABLE inactive");
            assert_ne!(w.low & 1 << 7, 0, "STEP low");
            assert_eq!((w.high | w.low) & 1 << 15, 0, "the driver's line");
            let used = rp2040_motors(b, &[]);
            if i == 0 {
                assert!(used.is_ok());
                continue;
            }
            let e = used.unwrap_err();
            assert!(
                e.contains("stepper `E`: its driver is not a TMC2209"),
                "{i}: {e}"
            );
        }
    }

    #[test]
    fn rp2040_step_mirror_pins_and_refusals() {
        let b = rp_board("btt-skr-pico-v1.0");
        let (m, _) = rp2040_motors(&b, &["E"]).unwrap();
        let h = rp2040_header_pins(&b);
        let x = rp2040_step_mirror(&m, "GPIO29,GPIO0/GPIO1", 0, h).unwrap();
        assert_eq!(x.marker, Some(29));
        assert_eq!(x.step_pairs, [(11, 0)]);
        assert_eq!(x.dir, [Some(1), None, None, None]);
        assert_eq!(x.pins(), 1 << 29 | 1 | 2);
        let x = rp2040_step_mirror(&m, "-,-,GPIO0,GPIO1", 0, h).unwrap();
        assert_eq!((x.marker, x.step_pairs), (None, vec![(6, 0), (19, 1)]));
        for (spec, want) in [
            ("GPIO2,GPIO0", "GPIO0, GPIO1 or GPIO29"),
            ("-,PB5", "GPIO0, GPIO1 or GPIO29"),
            ("GPIO0,GPIO0", "listed twice"),
            ("-,-,-,-,GPIO0", "unused in this image"),
            ("-,-,-,-,-,-", "5 motor entries for 4 motors"),
            ("-,-", "no mirror pin"),
            ("-,,GPIO0", "an entry is empty"),
        ] {
            let e = rp2040_step_mirror(&m, spec, 0, h).unwrap_err();
            assert!(e.contains(want), "{spec}: {e}");
        }
        let e = rp2040_step_mirror(&m, "GPIO29", 1 << 29, h).unwrap_err();
        assert!(e.contains("used by the board"), "{e}");
        // The SHT36 V3 has none of the three on a header: GPIO29 is the
        // LDC1612's INTB output, GPIO1 the CAN or RS232 receiver's, GPIO0
        // their driver's input.
        let b = rp_board("mellow-fly-sht36-v3");
        let (m, _) = rp2040_motors(&b, &[]).unwrap();
        for pin in ["GPIO0", "GPIO1", "GPIO29"] {
            for spec in [pin.to_string(), format!("-,{pin}"), format!("-,-/{pin}")] {
                let e = rp2040_step_mirror(&m, &spec, 0, rp2040_header_pins(&b)).unwrap_err();
                assert!(e.contains("on no header of this board"), "{spec}: {e}");
            }
        }
    }

    #[test]
    fn rp2040_safe_words_of_the_eddy_are_empty() {
        let w = default_link_words(&rp_board("btt-eddy-usb")).unwrap();
        assert_eq!(w, SafeWords::default());
    }

    #[test]
    fn rp2040_safe_words_refuse_two_levels_and_stm32_pins() {
        let skr = skr();
        let e = default_link_words(&skr).unwrap_err();
        assert!(e.contains("is not GPIO0..GPIO29"), "{e}");
        // One pin at both levels, in either order (the board loader
        // refuses a pin two resources share, so the triples are built
        // here, not from a board file).
        for pins in [
            [("X", "GPIO12", true), ("HE", "GPIO12", false)],
            [("HE", "GPIO12", false), ("X", "GPIO12", true)],
        ] {
            let e = rp2040_safe_words_of(pins).unwrap_err();
            assert!(e.contains("GPIO12 is safe at both levels"), "{e}");
        }
        // The same pin twice at one level is one bit.
        let w = rp2040_safe_words_of([("A", "GPIO3", false), ("B", "GPIO3", false)]).unwrap();
        assert_eq!(
            w,
            SafeWords {
                high: 0,
                low: 1 << 3
            }
        );
        // Pins outside the bank or not canonical.
        for p in ["GPIO30", "GPIO05", "PA1"] {
            let e = rp2040_safe_words_of([("X", p, true)]).unwrap_err();
            assert!(e.contains("is not GPIO0..GPIO29"), "{p}: {e}");
        }
        // Both ends of the bank.
        let w = rp2040_safe_words_of([("A", "GPIO0", true), ("B", "GPIO29", false)]).unwrap();
        assert_eq!(
            w,
            SafeWords {
                high: 1,
                low: 1 << 29
            }
        );
    }

    /// The SKR Pico's board file with one line changed, loaded.
    fn skr_pico_with(from: &str, to: &str) -> Board {
        rp_board_with("btt-skr-pico-v1.0", from, to)
    }

    /// Board `id`'s file with one line changed, loaded.
    fn rp_board_with(id: &str, from: &str, to: &str) -> Board {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let src = std::fs::read_to_string(format!(
            "{}/../../configs/boards/{id}.board.kdl",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        assert_eq!(src.matches(from).count(), 1, "{from}");
        let src = src.replacen(from, to, 1);
        let dir = std::env::temp_dir().join(format!(
            "kiseki-rp-board-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join(format!("{id}.board.kdl"));
        std::fs::write(&f, src).unwrap();
        let b = Board::load(&f);
        let _ = std::fs::remove_dir_all(&dir);
        b.unwrap()
    }

    /// Every pin class follows its `active-low`: a heater, a pwm-output and
    /// a STEP line marked active-low go to the high mask (no current board
    /// has one), an active-high ENABLE to the low mask.
    #[test]
    fn rp2040_safe_words_follow_active_low_per_class() {
        let base = default_link_words(&rp_board("btt-skr-pico-v1.0")).unwrap();
        for (from, to, n) in [
            (
                "heater \"HB\" pin=\"GPIO21\" active-low=#false",
                "heater \"HB\" pin=\"GPIO21\" active-low=#true",
                21,
            ),
            (
                "pin=\"GPIO17\" active-low=#false",
                "pin=\"GPIO17\" active-low=#true",
                17,
            ),
            ("step \"GPIO11\"", "step \"GPIO11\" active-low=#true", 11),
        ] {
            let w = default_link_words(&skr_pico_with(from, to)).unwrap();
            assert_eq!(w.high, base.high | 1 << n, "{to}");
            assert_eq!(w.low, base.low & !(1 << n), "{to}");
        }
        let w = default_link_words(&skr_pico_with(
            "enable \"GPIO12\" active-low=#true",
            "enable \"GPIO12\" active-low=#false",
        ))
        .unwrap();
        assert_eq!(w.high, base.high & !(1 << 12));
        assert_eq!(w.low, base.low | 1 << 12);
    }

    /// The SKR Pico's heaters on SIO, its fans on slices 0, 1, 2 at the
    /// board's 100 Hz (`pwm-hz` default), slice 2's B channel (HB) not
    /// used by the slice; every gate in the safe low mask.
    #[test]
    fn rp2040_power_of_the_skr_pico() {
        let b = rp_board("btt-skr-pico-v1.0");
        let p = rp2040_power(&b, true, 125_000_000).unwrap();
        let g = |v: &[Rp2040Gate]| -> Vec<(String, u8, bool, Option<(u8, bool)>)> {
            v.iter()
                .map(|g| (g.name.clone(), g.pin, g.active_low, g.hw))
                .collect()
        };
        assert_eq!(
            g(&p.heaters),
            [
                ("HB".into(), 21, false, None),
                ("HE".into(), 23, false, None)
            ]
        );
        assert_eq!(
            g(&p.pwm_outputs),
            [
                ("FAN1".into(), 17, false, Some((0, true))),
                ("FAN2".into(), 18, false, Some((1, false))),
                ("FAN3".into(), 20, false, Some((2, false))),
            ]
        );
        let t = crate::pwm::Rp2040Slice::for_hz(125_000_000, 100).unwrap();
        assert_eq!(
            p.slices,
            [
                Rp2040PwmSlice {
                    slice: 0,
                    timing: t,
                    a: None,
                    b: Some(false)
                },
                Rp2040PwmSlice {
                    slice: 1,
                    timing: t,
                    a: Some(false),
                    b: None
                },
                Rp2040PwmSlice {
                    slice: 2,
                    timing: t,
                    a: Some(false),
                    b: None
                },
            ]
        );
        let w = default_link_words(&b).unwrap();
        for x in p.heaters.iter().chain(&p.pwm_outputs) {
            assert_ne!(w.low & 1 << x.pin, 0, "{}", x.name);
        }
        // `hardware-pwm "off"`: every fan on SIO, no slice.
        let p = rp2040_power(&b, false, 125_000_000).unwrap();
        assert!(p.pwm_outputs.iter().all(|g| g.hw.is_none()));
        assert!(p.slices.is_empty());
        // The Eddy USB has none.
        assert_eq!(
            rp2040_power(&rp_board("btt-eddy-usb"), true, 125_000_000).unwrap(),
            Rp2040Power::default()
        );
    }

    /// An active-low fan's channel is inverted; a `pwm-hz` of the board
    /// file reaches the slice; a frequency without an 8-bit divider is
    /// refused.
    #[test]
    fn rp2040_power_polarity_frequency_and_refusals() {
        let b = skr_pico_with(
            "pin=\"GPIO18\" active-low=#false pwm=\"PWM1_A\"",
            "pin=\"GPIO18\" active-low=#true pwm=\"PWM1_A\" pwm-hz=25000",
        );
        let p = rp2040_power(&b, true, 125_000_000).unwrap();
        let s1 = p.slices.iter().find(|s| s.slice == 1).unwrap();
        assert_eq!((s1.a, s1.b), (Some(true), None));
        assert_eq!(s1.timing.period(), 5_000);
        // 10 Hz fits (divider 191); at a 1 MHz clock 10 Hz leaves 100 000
        // counts (divider 2), 50 kHz only 20 counts: refused.
        let b = skr_pico_with(
            "pwm=\"PWM1_A\" connector",
            "pwm=\"PWM1_A\" pwm-hz=50000 connector",
        );
        let e = rp2040_power(&b, true, 1_000_000).unwrap_err();
        assert!(
            e.contains("PWM slice 1: 50000 Hz has no 8-bit divider"),
            "{e}"
        );
        assert!(rp2040_power(&b, true, 125_000_000).is_ok());
    }

    /// The SKR Pico's input slots: the four endstops, then the free
    /// header pins (PROBE, SERVOS, the Pi header's RXD0 and TXD0); GPIO20
    /// (LASER, the FAN3 signal) is not one. A driven pin's slot keeps its
    /// index and is unavailable.
    #[test]
    fn rp2040_inputs_of_the_skr_pico() {
        let b = rp_board("btt-skr-pico-v1.0");
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let v = rp2040_inputs(&d, 0).unwrap();
        let got: Vec<(&str, u8, bool, bool)> = v
            .iter()
            .map(|i| (i.name.as_str(), i.pin, i.available, i.rest_pull_down))
            .collect();
        // The endstops have 10 kOhm to 3.3 V on the board (buffered): no
        // MCU pull at rest. The header pins have none: the pad pull-down.
        assert_eq!(
            got,
            [
                ("X-STOP", 4, true, false),
                ("Y-STOP", 3, true, false),
                ("Z-STOP", 25, true, false),
                ("E0-STOP", 16, true, false),
                ("PROBE.2", 22, true, true),
                ("SERVOS.3", 29, true, true),
                ("PI.4", 1, true, true),
                ("PI.5", 0, true, true),
            ]
        );
        assert_eq!(rp2040_input_rest_down(&v), bits(&[22, 29, 1, 0]));
        // The name lookup the host uses (`Device::input_slot`) finds each
        // slot at its index. Both sides read `Device::input_table`, so
        // this checks the lookup; the literal list above is the real check.
        for (i, s) in v.iter().enumerate() {
            let (k, _) = d.input_slot(&s.name).unwrap();
            assert_eq!(usize::from(k), i, "{}", s.name);
        }
        // Mirror pins GPIO0 and GPIO29 driven: unavailable, same indices.
        let v = rp2040_inputs(&d, bits(&[0, 29])).unwrap();
        let avail: Vec<bool> = v.iter().map(|i| i.available).collect();
        assert_eq!(avail, [true, true, true, true, true, false, true, false]);
        // A driven pin is never touched by the input code: not in the mask.
        assert_eq!(rp2040_input_rest_down(&v), bits(&[22, 1]));
        // The Eddy USB has none.
        let e = rp_board("btt-eddy-usb");
        let d = e.resolve(&DeviceChoices::default()).unwrap();
        assert!(rp2040_inputs(&d, 0).unwrap().is_empty());
    }

    /// For every RP2040 board file: no SIO writer other than the heater
    /// code can reach a heater pin. The heater gates are disjoint from
    /// the STEP pins (`emit_sio`), ENABLE (`set_enabled`), DIR, every
    /// pin an analyser mirror or marker may use, every PWM output and
    /// slice pin (`power::init` hands only those to a slice), the status
    /// LED and LED data, and every input slot the image configures
    /// (`inputs::init`/`configure`, with the `driven` mask build.rs
    /// passes). The generated `board.rs` is these functions' output.
    #[test]
    fn rp2040_heater_pins_reach_no_other_sio_writer() {
        let dir = format!("{}/../../configs/boards", env!("CARGO_MANIFEST_DIR"));
        let mut checked = Vec::new();
        for e in std::fs::read_dir(&dir).unwrap() {
            let p = e.unwrap().path();
            if !p.to_string_lossy().ends_with(".board.kdl") {
                continue;
            }
            // Abstract bases (no `mcu`) do not load; the list below
            // catches an RP2040 board that stops loading.
            let Ok(b) = Board::load(&p) else {
                continue;
            };
            if kiseki_board::build_target::ChipFamily::of_chip(&b.mcu.chip)
                != Some(kiseki_board::build_target::ChipFamily::Rp2040)
            {
                continue;
            }
            let d = b.resolve(&DeviceChoices::default()).unwrap();
            let safe = default_link_words(&b).unwrap();
            let (motors, bus) = rp2040_motors(&b, &[]).unwrap();
            for hw in [true, false] {
                let p = rp2040_power(&b, hw, 125_000_000).unwrap();
                let heaters = p.heaters.iter().fold(0u32, |w, g| w | 1 << g.pin);
                // Every heater in the boot code's safe masks at its
                // inactive level, and on SIO.
                for g in &p.heaters {
                    let m = if g.active_low { safe.high } else { safe.low };
                    assert_ne!(m & 1 << g.pin, 0, "{}: {}", b.id, g.name);
                    assert_eq!(g.hw, None, "{}: {}", b.id, g.name);
                }
                let mut others: Vec<(&str, u32)> = Vec::new();
                for m in &motors {
                    others.push(("STEP", 1 << m.step.0));
                    others.push(("ENABLE", 1 << m.enable.0));
                    others.push(("DIR", 1 << m.dir.0));
                }
                if let Some(bus) = &bus {
                    others.push(("driver UART", bus.pins()));
                }
                // A mirror or marker may use a candidate pin the board
                // does not use (`rp2040_step_mirror` refuses the rest).
                let reserved = d
                    .reserved_pins
                    .iter()
                    .filter_map(|p| bank_pin(p.as_str()))
                    .fold(0u32, |w, n| w | 1 << n);
                others.push(("mirror", bits(&RP2040_MIRROR_PINS) & !reserved));
                // The heater pins are the board's, so the mirror refuses them.
                assert_eq!(reserved & heaters, heaters, "{}", b.id);
                others.push((
                    "PWM output",
                    p.pwm_outputs.iter().fold(0, |w, g| w | 1 << g.pin),
                ));
                for s in &p.slices {
                    let pins = p
                        .pwm_outputs
                        .iter()
                        .filter(|g| g.hw.is_some_and(|(n, _)| n == s.slice))
                        .fold(0u32, |w, g| w | 1 << g.pin);
                    others.push(("PWM slice", pins));
                }
                if let Some((_, o)) = b.status_led() {
                    others.push(("status LED", bank_pin(o.pin.as_str()).map_or(0, |n| 1 << n)));
                }
                let driven = safe.high
                    | safe.low
                    | motors.iter().fold(0u32, |w, m| {
                        w | 1 << m.step.0 | 1 << m.dir.0 | 1 << m.enable.0
                    });
                let inputs = rp2040_inputs(&d, driven).unwrap();
                others.push((
                    "input",
                    inputs
                        .iter()
                        .filter(|i| i.available)
                        .fold(0, |w, i| w | 1 << i.pin),
                ));
                for (what, mask) in others {
                    assert_eq!(
                        heaters & mask,
                        0,
                        "{}: a heater pin is also a {what} pin",
                        b.id
                    );
                }
            }
            checked.push(b.id.clone());
        }
        checked.sort();
        assert_eq!(
            checked,
            ["btt-eddy-usb", "btt-skr-pico-v1.0", "mellow-fly-sht36-v3"]
        );
    }

    fn skr() -> Board {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../configs/boards/btt-skr-mini-e3-v3.0.board.kdl"
        );
        Board::load(p).unwrap()
    }

    /// The Sovol Zero toolhead's board file with `extra` appended (and
    /// `edits` applied), loaded from a file of its own under the temp dir.
    fn sovol_toolhead_with(name: &str, edits: &[(&str, &str)], extra: &str) -> Board {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../configs/boards/sovol-zero-toolhead.board.kdl"
        );
        let mut text = std::fs::read_to_string(p).unwrap();
        for (old, new) in edits {
            assert!(text.contains(old), "{old}");
            text = text.replace(old, new);
        }
        text += extra;
        let dir = std::env::temp_dir().join(format!("kiseki-tables-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join(format!("{name}.board.kdl"));
        std::fs::write(&f, text).unwrap();
        let b = Board::load(&f).unwrap();
        let _ = std::fs::remove_file(&f);
        let _ = std::fs::remove_dir(&dir); // fails while another test uses it
        b
    }

    fn octopus_h723() -> Board {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../configs/boards/btt-octopus-v1.1-h723.board.kdl"
        );
        Board::load(p).unwrap()
    }

    /// `motor-groups` (motor groups slice 4): the group table, and every
    /// refusal with its reason.
    #[test]
    fn motor_groups_option() {
        let b = octopus_h723();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        park_motors(&mut r, &["MOTOR7"]).unwrap();
        let m = &r.motors;
        assert_eq!(
            motor_groups(m, "MOTOR2+MOTOR3+MOTOR4").unwrap(),
            [0b1_1100, 0, 0, 0]
        );
        assert_eq!(
            motor_groups(m, " MOTOR0 + MOTOR1 , MOTOR2+MOTOR3, MOTOR4+MOTOR5 ,").unwrap(),
            [0b11, 0b1100, 0b11_0000, 0]
        );
        for (spec, why) in [
            ("", "no group"),
            (" , ,", "no group"),
            (" , + ", "two or more motors"),
            (
                "MOTOR0+MOTOR1,MOTOR2+MOTOR3,MOTOR4+MOTOR5,MOTOR6+MOTOR0,MOTOR1+MOTOR2",
                "at most 4",
            ),
            ("MOTOR2", "two or more motors"),
            ("MOTOR2+MOTOR9", "no motor `MOTOR9`"),
            ("MOTOR6+MOTOR7", "left unused"),
            ("MOTOR2+MOTOR3,MOTOR3+MOTOR4", "in two groups"),
            ("MOTOR2+MOTOR2", "in two groups or named twice"),
            ("MOTOR3+MOTOR2", "board order"),
            ("MOTOR4+MOTOR5,MOTOR2+MOTOR3", "board order"),
        ] {
            let e = motor_groups(m, spec).unwrap_err();
            assert!(e.contains(why), "{spec}: {e}");
        }
    }

    /// Driver SPI (ksk-fu66, ksk-4jik): the Octopus's sockets on SPI1
    /// (hardware), the Manta's on the bit-banged MOT-SPI; the pins leave
    /// the input table; a bus not on a hardware pin set is refused; a
    /// soldered SPI driver gets its chip select.
    #[test]
    fn driver_spi_buses() {
        let b = octopus_h723();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        assert!(r.motors.iter().all(|m| m.socket_spi && m.spi_cs.is_none()));
        let bus = r.driver_spi.clone().unwrap();
        assert_eq!(
            (
                bus.periph.as_deref(),
                bus.sck.as_str(),
                bus.miso.as_str(),
                bus.mosi.as_str()
            ),
            (Some("SPI1"), "PA5", "PA6", "PA7")
        );
        // On the G0 table SPI1 has the same pins; on the H723's: fits.
        driver_spi(&mut r, crate::chip::Family::H7).unwrap();
        assert!(
            r.inputs
                .iter()
                .filter(|i| ["PA5", "PA6", "PA7"].contains(&i.pin.as_str()))
                .all(|i| !i.available)
        );
        // No SPI entry in the table yet: nothing to open for the drivers.
        assert_eq!(driver_spi_render(&r), "");
        let mut with = r.clone();
        let m = kiseki_board::build_options::parse_socket_modules("MOTOR0=tmc5160").unwrap();
        driver_table(&b, &mut with, &m, crate::chip::Family::H7).unwrap();
        let s = driver_spi_render(&with);
        assert!(s.contains("crate::driver_spi::Bus::hardware($p.SPI1, $p.PA5, $p.PA6, $p.PA7)"));
        // The socket's comm pin is the module's chip select, push-pull high.
        let t = driver_table_render(&with);
        assert!(t.contains("macro_rules! driver_cs { ($p:ident) => { [Some(crate::drivers::cs($p.PC4)), None, None, None, None, None, None, None] }; }"), "{t}");
        assert!(!t.contains("driver_lines"), "{t}");
        // The other sockets' comm pins idle with pull-up.
        assert!(t.contains("let pins: [embassy_stm32::gpio::Flex<'static>; 7] = [crate::drivers::idle($p.PD11), "), "{t}");
        // A hardware bus on pins its peripheral does not have: refused.
        let mut bad = r.clone();
        bad.driver_spi.as_mut().unwrap().mosi = "PG6".into();
        assert!(
            driver_spi(&mut bad, crate::chip::Family::H7)
                .unwrap_err()
                .contains("peripheral=\"none\"")
        );
        // The F4 builds no hardware SPI bus: refused by name, before the
        // (empty) table.
        let e = driver_spi(&mut r.clone(), crate::chip::Family::F4).unwrap_err();
        assert_eq!(
            e,
            "driver spi-bus `SPI1-BUS` (SPI1): no hardware SPI bus is built for the STM32F4 yet; a bus written `peripheral=\"none\"` is bit-banged"
        );

        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../configs/boards/btt-manta-m8p-v2.0.board.kdl"
        );
        let b = Board::load(p).unwrap();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        let bus = r.driver_spi.clone().unwrap();
        assert_eq!(
            (
                bus.periph,
                bus.sck.as_str(),
                bus.miso.as_str(),
                bus.mosi.as_str()
            ),
            (None, "PG8", "PG7", "PG6")
        );
        driver_spi(&mut r, crate::chip::Family::H7).unwrap();
        let m = kiseki_board::build_options::parse_socket_modules("M2=tmc5160").unwrap();
        driver_table(&b, &mut r, &m, crate::chip::Family::H7).unwrap();
        let s = driver_spi_render(&r);
        assert!(s.contains("crate::driver_spi::Bus::gpio($p.PG8, $p.PG7, $p.PG6)"));
        assert!(s.contains("bit-banged (SCK PG8, MISO PG7, MOSI PG6)"));

        // A soldered TMC5160 (the shape of a board like the Sovol Zero's).
        let text = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../configs/boards/btt-skr-mini-e3-v3.0.board.kdl"
        ))
        .unwrap()
        .replacen(
            "driver \"tmc2209\" {\n        uart-bus \"TMC-UART-BUS\" address=0",
            "driver \"tmc5160\" {\n        spi-bus \"SPI1-BUS\" cs=\"PC2\"",
            1,
        );
        let dir = std::env::temp_dir().join(format!("kiseki-spi-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("spi-test.board.kdl");
        std::fs::write(&f, text).unwrap();
        let b = Board::load(&f).unwrap();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        assert_eq!(r.motors[0].spi_cs.as_deref(), Some("PC2"));
        assert_eq!(r.motors[0].driver_address, None);
        driver_spi(&mut r, crate::chip::Family::G0).unwrap();
        driver_table(&b, &mut r, &[], crate::chip::Family::G0).unwrap();
        let s = driver_table_render(&r);
        assert!(
            s.contains("[Some(crate::drivers::cs($p.PC2)), None, None, None]"),
            "{s}"
        );
        assert!(driver_spi_render(&r).contains("driver_spi_bus"));
        // The bus selected by name: kept, nothing parked.
        let mut on = resources(&d, &[], None).unwrap();
        assert_eq!(select_driver_spi(&b, &mut on, Some("SPI1-BUS")), Ok(vec![]));
        assert_eq!(on.motors[0].spi_cs.as_deref(), Some("PC2"));
        // Without the option the soldered driver is left unused.
        let mut off = resources(&d, &[], None).unwrap();
        assert_eq!(
            select_driver_spi(&b, &mut off, None),
            Ok(vec![off.motors[0].name.clone()])
        );
        assert!(off.motors[0].unused && off.motors[0].spi_cs.is_none());
        assert!(off.driver_spi.is_none());
        driver_table(&b, &mut off, &[], crate::chip::Family::G0).unwrap();
        assert_eq!(driver_spi_render(&off), "");
        let s = driver_table_render(&off);
        assert!(!s.contains("driver_cs") && !s.contains("$p.PC2"), "{s}");
        // No unused driver while the bus runs: the parked list is empty.
        driver_spi(&mut on, crate::chip::Family::G0).unwrap();
        driver_table(&b, &mut on, &[], crate::chip::Family::G0).unwrap();
        assert!(
            driver_table_render(&on)
                .contains("let cs: [embassy_stm32::gpio::Output<'static>; 0] = []; cs")
        );

        // Two soldered TMC5160s on the bus, one left unused while the bus
        // runs for the other (delta review 1): the unused one's chip select
        // is taken and held high, never left floating, and nothing
        // addresses it.
        let text2 = std::fs::read_to_string(&f).unwrap().replacen(
            "driver \"tmc2209\" {\n        uart-bus \"TMC-UART-BUS\" address=2",
            "driver \"tmc5160\" {\n        spi-bus \"SPI1-BUS\" cs=\"PA15\"",
            1,
        );
        assert!(
            text2.contains("cs=\"PA15\""),
            "the second driver was not replaced"
        );
        let f2 = dir.join("spi-test2.board.kdl");
        std::fs::write(&f2, text2).unwrap();
        let b2 = Board::load(&f2).unwrap();
        let d2 = b2.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d2, &[], None).unwrap();
        let y = r.motors[1].name.clone();
        assert_eq!(r.motors[1].spi_cs.as_deref(), Some("PA15"));
        park_motors(&mut r, &[y.as_str()]).unwrap();
        assert_eq!(select_driver_spi(&b2, &mut r, Some("SPI1-BUS")), Ok(vec![]));
        driver_spi(&mut r, crate::chip::Family::G0).unwrap();
        driver_table(&b2, &mut r, &[], crate::chip::Family::G0).unwrap();
        let s = driver_table_render(&r);
        assert!(
            s.contains("[Some(crate::drivers::cs($p.PC2)), None, None, None]"),
            "{s}"
        );
        assert!(
            s.contains("let cs: [embassy_stm32::gpio::Output<'static>; 1] = [crate::drivers::cs($p.PA15)]; cs"),
            "{s}"
        );
        assert!(
            r.inputs
                .iter()
                .filter(|i| i.pin == "PA15")
                .all(|i| !i.available)
        );
        // The same wires given as pins: bit-banged on the hardware bus's pins.
        let mut pins = resources(&d, &[], None).unwrap();
        let bus = pins.driver_spi.clone().unwrap();
        let spec = format!("@{},@{},@{}", bus.sck, bus.miso, bus.mosi);
        assert_eq!(select_driver_spi(&b, &mut pins, Some(&spec)), Ok(vec![]));
        assert_eq!(pins.driver_spi.as_ref().unwrap().periph, None);
        let mut other = resources(&d, &[], None).unwrap();
        assert!(
            select_driver_spi(&b, &mut other, Some("@PA0,@PA1,@PA2"))
                .unwrap_err()
                .contains("SPI1-BUS")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The driver SPI bus is opened only when the build's option names it
    /// (`spi-bus`, derived from a config that declares the bus):
    /// without it no bus, no pins taken, no socket takes SPI modules.
    #[test]
    fn driver_spi_bus_only_with_the_option() {
        let b = octopus_h723();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        for v in [None, Some("off"), Some("")] {
            let mut r = r.clone();
            assert_eq!(select_driver_spi(&b, &mut r, v), Ok(vec![]));
            assert!(r.driver_spi.is_none());
            assert!(r.motors.iter().all(|m| !m.socket_spi && !m.unused));
            driver_spi(&mut r, crate::chip::Family::H7).unwrap();
            // SPI1's pins stay where the board puts them (inputs kept).
            assert!(
                r.inputs
                    .iter()
                    .filter(|i| ["PA5", "PA6", "PA7"].contains(&i.pin.as_str()))
                    .all(|i| i.available)
            );
            assert_eq!(driver_spi_render(&r), "");
        }
        // A name the board does not have is refused (another board bus
        // leaves the drivers without one: the SKR below).
        assert!(
            select_driver_spi(&b, &mut r.clone(), Some("SPI9-BUS"))
                .unwrap_err()
                .contains("`SPI1-BUS`")
        );
        assert_eq!(select_driver_spi(&b, &mut r, Some("SPI1-BUS")), Ok(vec![]));
        assert!(r.driver_spi.is_some() && r.motors.iter().all(|m| m.socket_spi));
        let skr = Board::load(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../configs/boards/btt-skr-mini-e3-v3.0.board.kdl"
        ))
        .unwrap();
        let d = skr.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        assert_eq!(
            select_driver_spi(&skr, &mut r, Some("SPI1-BUS")),
            Ok(vec![])
        );
        assert!(r.driver_spi.is_none());
    }

    /// With a step on both edges a fault forces every safe level but
    /// STEP's: each driver is still released, each heater still off.
    #[test]
    fn a_fault_on_both_edges_forces_all_but_step() {
        let b = octopus_h723();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let r = resources(&d, &[], None).unwrap();
        let safe = safe_levels(&r);
        assert_eq!(fault_levels(&r, false), safe);
        let fault = fault_levels(&r, true);
        for m in &r.motors {
            let on = |s: &Sig| {
                let (port, n) = port_pin(&s.pin).unwrap();
                fault.contains(&(port, n, s.active_low))
            };
            assert!(on(&m.enable) && !on(&m.step), "{}", m.name);
        }
        assert_eq!(fault.len(), safe.len() - r.motors.len());
        assert!(fault.iter().all(|l| safe.contains(l)));
        // No register bus in the empty sockets: refused, naming the motor.
        let e = both_edges_drivers(&r).unwrap_err();
        assert!(e.contains("`MOTOR0`"), "{e}");
    }

    /// On every board, in both modes: what a fault forces has every driver
    /// enable, heater and PWM output at its inactive level, and what it
    /// leaves alone has STEP pins only.
    #[test]
    fn a_fault_releases_drivers_and_heaters_on_every_board() {
        let dir = format!("{}/../../configs/boards", env!("CARGO_MANIFEST_DIR"));
        let (mut stm32, mut rp) = (0, 0);
        for e in std::fs::read_dir(&dir).unwrap() {
            let p = e.unwrap().path();
            if !p.to_string_lossy().ends_with(".board.kdl") {
                continue;
            }
            // Abstract bases (no `mcu`) do not load.
            let Ok(b) = Board::load(&p) else {
                continue;
            };
            let d = b.resolve(&DeviceChoices::default()).unwrap();
            if kiseki_board::build_target::ChipFamily::of_chip(&b.mcu.chip)
                == Some(kiseki_board::build_target::ChipFamily::Rp2040)
            {
                let safe = default_link_words(&b).unwrap();
                let (motors, _) = rp2040_motors(&b, &[]).unwrap();
                let release = rp2040_release_pins(&b);
                for m in &motors {
                    assert_ne!(release & 1 << m.enable.0, 0, "{} {}", b.id, m.name);
                }
                for both in [false, true] {
                    let kept = rp2040_step_pins_kept(&motors, both);
                    assert_eq!(kept.count_ones() as usize, usize::from(both) * motors.len());
                    assert_eq!(kept & release, 0, "{}", b.id);
                    assert_eq!((safe.high | safe.low) & !kept & release, release);
                }
                rp += usize::from(!motors.is_empty());
                continue;
            }
            let Ok(r) = resources(&d, &[], None) else {
                continue;
            };
            let release = release_levels(&r);
            assert_eq!(release.len(), r.motors.len() + r.held.len(), "{}", b.id);
            for both in [false, true] {
                let fault = fault_levels(&r, both);
                assert!(release.iter().all(|l| fault.contains(l)), "{}", b.id);
                for l in safe_levels(&r).iter().filter(|l| !fault.contains(l)) {
                    let step = |m: &Motor| port_pin(&m.step.pin) == Some((l.0, l.1));
                    assert!(both && r.motors.iter().any(step), "{} {l:?}", b.id);
                }
            }
            stm32 += usize::from(!r.motors.is_empty());
        }
        assert!(stm32 >= 8 && rp >= 1, "{stm32} {rp}");
    }

    #[test]
    fn octopus_eight_motors_on_four_step_ports() {
        let b = octopus_h723();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        assert_eq!(r.motors.len(), 8);
        // STEP on C, E, F, G.
        assert_eq!(step_ports(&r), vec![2, 4, 5, 6]);
        // Socket drivers have no register bus: no address, so fw-core does
        // not gate them (docs/motion.md "Step output", socket rule).
        assert!(r.motors.iter().all(|m| m.driver_address.is_none()));
        assert!(r.driver_bus.is_none());
        // Every socket has its comm line (DRIVERn_CS).
        let lines: Vec<_> = r
            .motors
            .iter()
            .map(|m| m.comm_pin.clone().unwrap())
            .collect();
        assert_eq!(
            lines,
            ["PC4", "PD11", "PC6", "PC7", "PF2", "PE4", "PE1", "PD3"]
        );
        // MOTOR7's DIR is PA14 (SWCLK).
        assert_eq!(r.motors[7].dir.pin, "PA14");
        let s = render(&r);
        assert!(s.contains("pub const MOTOR_COUNT: usize = 8;"));
        assert!(s.contains("pub const STEP_PORTS: [u8; 4] = [2, 4, 5, 6];"));
        assert!(s.contains("pub const MOTORS_PARKED: [&str; 0]"));
        assert!(s.contains("pub const MOTOR_AVAILABLE: [bool; MOTOR_COUNT] = [true, true, true, true, true, true, true, true];"));
        // Leaving MOTOR7 unused: still 8 motors at their board indices,
        // MOTOR7 an inert slot (ENABLE only), same safe levels.
        let before = safe_levels(&r);
        park_motors(&mut r, &["MOTOR7"]).unwrap();
        assert_eq!(r.motors.len(), 8);
        assert!(r.motors[7].unused && r.motors[..7].iter().all(|m| !m.unused));
        assert_eq!(safe_levels(&r), before);
        // MOTOR7's STEP (PE6) leaves port E to MOTOR6 (PE2): still 4 ports.
        assert_eq!(step_ports(&r), vec![2, 4, 5, 6]);
        let s = render(&r);
        assert!(s.contains("pub const MOTOR_COUNT: usize = 8;"));
        assert!(s.contains("pub const MOTOR_AVAILABLE: [bool; MOTOR_COUNT] = [true, true, true, true, true, true, true, false];"));
        assert!(s.contains("pub const MOTORS_PARKED: [&str; 1] = [\"MOTOR7\"];"));
        // The inert slot takes only its ENABLE pin:
        // its DIR, PA14 (SWCLK), is never configured.
        assert!(s.contains(&format!(
            "crate::hal::MotorPins::unused($p.{}, ",
            r.motors[7].enable.pin
        )));
        assert!(!s.contains("$p.PA14"), "PA14 left alone");
        // The comm pins are the driver table's (driver_table_render), never
        // the motor table's.
        assert!(!s.contains("$p.PD3") && !s.contains("$p.PC4"), "{s}");
        // A middle motor keeps the others' indices: MOTOR2 unused, MOTOR3
        // is still index 3.
        let mut r2 = resources(&d, &[], None).unwrap();
        park_motors(&mut r2, &["MOTOR2"]).unwrap();
        assert_eq!(r2.motors[3].name, "MOTOR3");
        assert!(r2.motors[2].unused);
        // MOTOR2's STEP is PF11, port F keeps MOTOR0 (PF13): 4 ports.
        assert_eq!(step_ports(&r2), vec![2, 4, 5, 6]);
        // MOTOR3 ENABLE PA0 high, MOTOR1 STEP PG0 low, BED PA1 low.
        assert!(before.contains(&(0, 0, true)) && before.contains(&(6, 0, false)));
        assert!(before.contains(&(0, 1, false)));
        let e = park_motors(&mut r, &["MOTOR9"]).unwrap_err();
        assert!(e.contains("no stepper `MOTOR9`"), "{e}");
        // Port G is handled on the H7 only.
        assert!(check_safe_ports(&r, &[0, 1, 2, 3, 4, 5, 6, 7]).is_ok());
        let e = check_safe_ports(&r, &[0, 1, 2, 3, 5]).unwrap_err();
        assert!(e.contains("port not handled"), "{e}");
    }

    #[test]
    fn octopus_thermal_beyond_the_wire_is_held() {
        let b = octopus_h723();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let r = resources(&d, &[], None).unwrap();
        assert_eq!((r.heaters, r.held.len(), r.adc.len()), (5, 11, 5));
        let (h, f, t) = thermal_beyond_wire(&r);
        assert_eq!(h, ["HE3"]);
        assert_eq!(f, ["FAN4", "FAN5"]);
        assert_eq!(t, ["T3"]);
        // All 11 outputs are forced inactive (active high: low).
        let safe = safe_levels(&r);
        for p in &r.held {
            let (port, n) = port_pin(&p.sig.pin).unwrap();
            assert!(safe.contains(&(port, n, false)), "{}", p.name);
        }
        let skr = skr();
        let d = skr.resolve(&DeviceChoices::default()).unwrap();
        let r = resources(&d, &[], None).unwrap();
        let (h, f, t) = thermal_beyond_wire(&r);
        assert!(h.is_empty() && f.is_empty() && t.is_empty());
    }

    #[test]
    fn skr_motors_in_board_order() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let r = resources(&d, &[], None).unwrap();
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
    fn skr_has_no_pins_by_default() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let r = resources(&d, &[], None).unwrap();
        // The status LED (PD8) stays with the firmware.
        assert!(r.pins.is_empty());
        assert!(render(&r).contains("pub const PIN_COUNT: usize = 0;"));
        let r = resources(&d, &["IO.1"], None).unwrap();
        // No LED, heater, PWM output or PS-ON pin is exposed.
        for forbidden in ["PD8", "PC8", "PC9", "PC6", "PC7", "PB15", "PC13"] {
            assert!(r.pins.iter().all(|p| p.sig.pin != forbidden));
        }
    }

    #[test]
    fn spare_pins_append_and_are_checked() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let r = resources(&d, &["IO.1", "EXP1.3"], None).unwrap();
        let p: Vec<(&str, &str)> = r
            .pins
            .iter()
            .map(|p| (p.name.as_str(), p.sig.pin.as_str()))
            .collect();
        assert_eq!(p, [("IO.1", "PD5"), ("EXP1.3", "PD6")]);
        // Not header pins, power pins, on-board pins, duplicates.
        assert!(resources(&d, &["HE0"], None).is_err());
        assert!(resources(&d, &["@PD5"], None).is_err());
        assert!(resources(&d, &["EXP1.1"], None).is_err());
        assert!(resources(&d, &["SPI1.4"], None).is_err()); // PA5, SPI1 bus
        assert!(resources(&d, &["IO.1", "IO.1"], None).is_err());
        assert!(resources(&d, &["NOPE.1"], None).is_err());
    }

    fn ebb36() -> Board {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../configs/boards/btt-ebb36-v1.2.board.kdl"
        );
        Board::load(p).unwrap()
    }

    const G0_RESERVED: &[(u8, &str)] = &[(2, "device tick"), (4, "time driver"), (16, "entropy")];

    #[test]
    fn hw_pwm_per_board() {
        // SKR: FAN0/FAN1 on TIM3_CH1/CH2 (AF1), FAN2 (PB15) on TIM15_CH2, AF5.
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        assert_eq!(
            hw_pwm(&mut r, G0_RESERVED, false).unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            r.hw_pwm,
            [
                Some(PwmChannel {
                    timer: 3,
                    channel: 1,
                    af: 1,
                    hz: 100
                }),
                Some(PwmChannel {
                    timer: 3,
                    channel: 2,
                    af: 1,
                    hz: 100
                }),
                Some(PwmChannel {
                    timer: 15,
                    channel: 2,
                    af: 5,
                    hz: 100
                })
            ]
        );
        let s = hw_pwm_render(&r);
        assert!(s.contains("pub const HW_PWM: [Option<(u8, u8, u8, u32)>; 3] = [Some((3, 1, 1, 100)), Some((3, 2, 1, 100)), Some((15, 2, 5, 100))];"), "{s}");
        assert!(
            s.contains("pwm_timer!(3, embassy_stm32::pac::TIM3, $p.TIM3,"),
            "{s}"
        );
        assert!(s.contains("pwm_timer!(15, embassy_stm32::pac::TIM15, $p.TIM15, embassy_stm32::pac::timer::vals::Ocm::PWM_MODE1, true, single, 100, [(2, 1, false, 1, 15, 5)], period)"), "{s}");
        assert!(s.contains("2 => embassy_stm32::pac::TIM15.ccr(1).write(|w| w.set_ccr(ccr))"));
        assert!(s.contains("embassy_stm32::pac::TIM15.ccr(1).write(|w| w.set_ccr(0)); embassy_stm32::pac::TIM15.egr().write(|w| w.set_ug(true));"));
        // `hardware-pwm "off"`: every PWM output software, nothing set up.
        let mut sw = resources(&d, &[], None).unwrap();
        hw_pwm(&mut sw, G0_RESERVED, true).unwrap();
        assert!(sw.hw_pwm.iter().all(Option::is_none));
        assert!(hw_pwm_render(&sw).contains("pub fn hw_pwm_safe() { }"));
        assert!(hw_pwm_render(&sw).contains("pub fn hw_pwm_park() { }"));
        // EBB36: both PWM outputs software (PA0/PA1 have only TIM2 channels).
        let b = ebb36();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        hw_pwm(&mut r, G0_RESERVED, false).unwrap();
        assert_eq!(r.hw_pwm, [None, None]);
        // Octopus H723: FAN0..FAN3 on TIM1/TIM15/TIM4; FAN4/FAN5 software.
        let b = octopus_h723();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        hw_pwm(&mut r, &[(2, "tick"), (3, "time driver")], false).unwrap();
        let t: Vec<Option<(u8, u8, u8)>> = r
            .hw_pwm
            .iter()
            .map(|p| p.map(|p| (p.timer, p.channel, p.af)))
            .collect();
        assert_eq!(
            t,
            [
                Some((1, 1, 1)),
                Some((15, 1, 4)),
                Some((4, 1, 2)),
                Some((4, 2, 2)),
                None,
                None
            ]
        );
        let s = hw_pwm_render(&r);
        assert!(
            s.contains("vals::OcmGp::PWM_MODE1, true, pair, 100, [(0, 0, false, 0, 8, 1)]"),
            "{s}"
        );
        assert!(s.contains("(4, embassy_stm32::pac::TIM4, $p.TIM4, embassy_stm32::pac::timer::vals::OcmGp::PWM_MODE1, false, pair, 100, [(2, 0, false, 3, 12, 2), (3, 1, false, 3, 13, 2)]"), "{s}");
    }

    #[test]
    fn hw_pwm_refuses_reserved_and_conflicts() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let base = resources(&d, &[], None).unwrap();
        let p = |timer, channel, hz| {
            Some(PwmChannel {
                timer,
                channel,
                af: 1,
                hz,
            })
        };
        let run = |pwm: Vec<Option<PwmChannel>>| {
            let mut r = base.clone();
            r.hw_pwm = pwm;
            hw_pwm(&mut r, G0_RESERVED, false)
        };
        let e = run(vec![p(4, 1, 100), None, None]).unwrap_err();
        assert!(
            e.contains("pwm-output `FAN0`: TIM4_CH1: TIM4 is this firmware's time driver"),
            "{e}"
        );
        let e = run(vec![p(2, 3, 100), None, None]).unwrap_err();
        assert!(e.contains("TIM2 is this firmware's device tick"), "{e}");
        let e = run(vec![None, p(5, 1, 100), None]).unwrap_err();
        assert!(e.contains("TIM5: not a timer this firmware drives"), "{e}");
        let e = run(vec![None, None, p(16, 2, 100)]).unwrap_err();
        assert!(e.contains("entropy"), "{e}");
        let e = run(vec![None, None, p(17, 2, 100)]).unwrap_err();
        assert!(e.contains("TIM17 has no channel 2"), "{e}");
        let e = run(vec![p(3, 1, 100), p(3, 1, 100), None]).unwrap_err();
        assert!(
            e.contains("TIM3_CH1 is already the PWM channel of pwm-output `FAN0`"),
            "{e}"
        );
        let e = run(vec![p(3, 1, 100), p(3, 2, 200), None]).unwrap_err();
        assert!(e.contains("one frequency per timer"), "{e}");
        run(vec![p(3, 1, 100), p(3, 2, 100), p(15, 2, 25_000)]).unwrap();
    }

    /// RP2040 pins `GPIO<n>` are bank pins 0..=29, never STM32 port pins
    /// (and the reverse): the tables do not map a name of the wrong chip
    /// family, so an STM32 build keeps refusing `GPIO<n>` names.
    #[test]
    fn pin_names_of_the_other_chip_family_are_not_mapped() {
        assert_eq!(bank_pin("GPIO0"), Some(0));
        assert_eq!(bank_pin("GPIO19"), Some(19));
        assert_eq!(bank_pin("GPIO29"), Some(29));
        for bad in [
            "GPIO30", "GPIO", "GPIO-1", "GPIO+5", "GPIO05", "GPIOA", "gpio5", "PA5", "PB13",
        ] {
            assert_eq!(bank_pin(bad), None, "{bad}");
        }
        for rp in ["GPIO0", "GPIO5", "GPIO21", "GPIO29"] {
            assert_eq!(port_pin(rp), None, "{rp}");
        }
        assert_eq!(port_pin("PB13"), Some((1, 13)));
        assert_eq!(port_pin("PA16"), None);
        // The SKR's motor 0 with RP names (the board loader refuses such a
        // file; a hand-built `Resources` is refused by the build checks as
        // on any unknown pin).
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        r.motors[0].step.pin = "GPIO5".into();
        r.motors[0].enable.pin = "GPIO21".into();
        assert!(!safe_levels(&r).iter().any(|&(_, n, _)| n == 21 || n == 5));
        let e = check_safe_ports(&r, &[0, 1, 2, 3]).unwrap_err();
        assert!(e.contains("not a GPIO port pin"), "{e}");
    }

    #[test]
    fn neopixel_per_board() {
        // SKR: PA8 TIM1_CH1 AF2; update request 25.
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        hw_pwm(&mut r, G0_RESERVED, false).unwrap();
        assert_eq!(
            neopixel(&mut r, G0_RESERVED, true, false).unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            r.neopixels,
            [Neopixel {
                name: "Neopixel1".into(),
                pin: "PA8".into(),
                timer: 1,
                channel: 1,
                n: false,
                af: 2
            }]
        );
        // The line rests low from boot.
        assert!(safe_levels(&r).contains(&(0, 8, false)));
        let s = neopixel_render(&r, true);
        assert!(
            s.contains(
                "NEOPIXEL: Option<(u8, u8, bool, &str, u8)> = Some((1, 1, false, \"PA8\", 2));"
            ),
            "{s}"
        );
        assert!(s.contains("crate::neopixel::timer_init!(1, embassy_stm32::pac::TIM1, $p.TIM1, embassy_stm32::pac::timer::vals::OcmGp::PWM_MODE1, 0, false, 0, 8, 2, 25, $p.DMA1_CH3)"), "{s}");
        assert!(
            s.contains("pub fn neopixel_park() { crate::hal::pin_to_output(0, 8); }"),
            "{s}"
        );
        // EBB36: PD3 TIM1_CH2N AF2 (complementary output).
        let b = ebb36();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        neopixel(&mut r, G0_RESERVED, true, false).unwrap();
        let s = neopixel_render(&r, true);
        assert!(
            s.contains("PWM_MODE1, 1, true, 3, 3, 2, 25, $p.DMA1_CH3)"),
            "{s}"
        );
        // `neopixel "off"`: nothing, the pin is not touched.
        let mut off = resources(&d, &[], None).unwrap();
        neopixel(&mut off, G0_RESERVED, true, true).unwrap();
        assert!(off.neopixels.is_empty());
        let s = neopixel_render(&off, true);
        assert!(
            s.contains("= None;")
                && s.contains("{{ None }}")
                && s.contains("pub fn neopixel_park() { }"),
            "{s}"
        );
        // The Octopus names no timer function: no chain.
        let b = octopus_h723();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let r = resources(&d, &[], None).unwrap();
        assert!(r.neopixels.is_empty());
        // A family without the driver: a warning, nothing rendered.
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        let w = neopixel(&mut r, G0_RESERVED, false, false).unwrap();
        assert!(w[0].contains("not built for this chip family"), "{w:?}");
        assert!(neopixel_render(&r, false).contains("= None;"));
    }

    #[test]
    fn neopixel_refuses_reserved_shared_and_unsupported_timers() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let fresh = || resources(&d, &[], None).unwrap();
        let with = |timer: u8, channel: u8, n: bool| {
            let mut r = fresh();
            hw_pwm(&mut r, G0_RESERVED, false).unwrap();
            r.neopixels = vec![Neopixel {
                name: "N".into(),
                pin: "PB9".into(),
                timer,
                channel,
                n,
                af: 2,
            }];
            neopixel(&mut r, G0_RESERVED, true, false)
        };
        assert!(with(17, 1, false).unwrap().is_empty());
        let e = with(16, 1, false).unwrap_err();
        assert!(e.contains("TIM16 is this firmware's entropy"), "{e}");
        let e = with(4, 4, false).unwrap_err();
        assert!(e.contains("TIM4 is this firmware's time driver"), "{e}");
        // TIM3 runs FAN0/FAN1; TIM15 runs FAN2.
        let e = with(3, 2, false).unwrap_err();
        assert!(e.contains("needs TIM1, TIM16 or TIM17"), "{e}");
        let e = with(15, 1, false).unwrap_err();
        assert!(e.contains("needs TIM1, TIM16 or TIM17"), "{e}");
        let e = with(17, 2, false).unwrap_err();
        assert!(e.contains("TIM17 has no channel 2"), "{e}");
        // A PWM output on the LED timer.
        let mut r = fresh();
        r.hw_pwm[0] = Some(PwmChannel {
            timer: 1,
            channel: 2,
            af: 2,
            hz: 100,
        });
        let e = neopixel(&mut r, G0_RESERVED, true, false).unwrap_err();
        assert!(
            e.contains("TIM1 is the hardware PWM timer of pwm-output `FAN0`"),
            "{e}"
        );
        // Requests: RM0444 Table 55.
        assert_eq!(stm32g0_tim_up_request(1), Some(25));
        assert_eq!(stm32g0_tim_up_request(17), Some(49));
        assert_eq!(stm32g0_tim_up_request(3), None);
    }

    /// The host's answer to "does the firmware drive this timer channel"
    /// (`kiseki_board::timers::pwm_refusal`, `led_refusal`,
    /// `reserved_when`: what `setup.chip_pins` and the board check's
    /// warning say) is what this crate's own checks do, for every chip of
    /// the build table and every timer channel, as `build.rs` calls them.
    #[test]
    fn host_timer_rules_agree_with_the_firmware_checks() {
        use kiseki_board::build_target::BUILD_TARGETS;
        use kiseki_board::timers::{
            TimerChannel, led_refusal, pwm_refusal, pwm_timer, reserved_when,
        };
        for t in 0..=24u8 {
            assert_eq!(TimerKind::of(t).map(|k| k.1), pwm_timer(t), "TIM{t}");
        }
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let base = resources(&d, &[], None).unwrap();
        let mut families = 0;
        for row in BUILD_TARGETS {
            let Some(family) = Family::of_chip(row.chip) else {
                continue;
            };
            families += 1;
            let chip = row.chip;
            let reserved = family.reserved_timers();
            // build.rs: the F1 builds software PWM only; the G0 drives LEDs.
            let sw = family == Family::F1;
            let g0 = family == Family::G0;
            for timer in 1..=24u8 {
                for channel in 1..=4u8 {
                    let c = TimerChannel {
                        timer,
                        channel,
                        af: 0,
                        n: false,
                    };
                    let pwm_ok = |reserved: &[(u8, &str)]| {
                        let mut r = base.clone();
                        r.hw_pwm = vec![
                            Some(PwmChannel {
                                timer,
                                channel,
                                af: 0,
                                hz: 100,
                            }),
                            None,
                            None,
                        ];
                        hw_pwm(&mut r, reserved, sw).is_ok() && r.hw_pwm[0].is_some()
                    };
                    let host = pwm_refusal(chip, &c);
                    assert_eq!(
                        pwm_ok(reserved),
                        host.is_none(),
                        "{chip} {} {host:?}",
                        c.name()
                    );
                    if family == Family::H7 {
                        let mut more = reserved.to_vec();
                        more.extend(PRECISE_DMA_TIMERS);
                        assert_eq!(
                            pwm_ok(&more),
                            host.is_none() && reserved_when(chip, timer).is_none(),
                            "{chip} {} with precise-dma",
                            c.name()
                        );
                    }
                    for n in [false, true] {
                        let c = TimerChannel { n, ..c };
                        let mut r = base.clone();
                        r.hw_pwm = vec![None, None, None];
                        r.neopixels = vec![Neopixel {
                            name: "N".into(),
                            pin: "PB9".into(),
                            timer,
                            channel,
                            n,
                            af: 0,
                        }];
                        let led_ok =
                            neopixel(&mut r, reserved, g0, false).is_ok_and(|w| w.is_empty());
                        let host = led_refusal(chip, &c);
                        assert_eq!(led_ok, host.is_none(), "{chip} {} {host:?}", c.name());
                    }
                    // A `pwm-output` never takes a complementary output.
                    assert!(pwm_refusal(chip, &TimerChannel { n: true, ..c }).is_some());
                }
            }
        }
        assert!(families >= 4);
    }

    #[test]
    fn test_neopixel_takes_a_free_pin_and_changes_the_hash() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let fresh = || resources(&d, &[], None).unwrap();
        let mut r = fresh();
        test_neopixel(&d, &mut r, "PB9:TIM17_CH1", &[]).unwrap();
        let w = neopixel(&mut r, G0_RESERVED, true, false).unwrap();
        // The test pin is the chain; the board's own pin only rests low.
        assert_eq!(r.neopixels[0].pin, "PB9");
        assert!(w[0].contains("`Neopixel1`"), "{w:?}");
        let s = neopixel_render(&r, true);
        assert!(s.contains("crate::neopixel::timer_init!(17, embassy_stm32::pac::TIM17, $p.TIM17, embassy_stm32::pac::timer::vals::OcmLimited::PWM_MODE1, 0, false, 1, 9, 2, 49, $p.DMA1_CH3)"), "{s}");
        assert!(
            safe_levels(&r).contains(&(1, 9, false)) && safe_levels(&r).contains(&(0, 8, false))
        );
        assert!(
            r.inputs
                .iter()
                .filter(|i| i.pin == "PB9")
                .all(|i| !i.available)
        );
        // Errors.
        for (spec, want) in [
            ("PB9", "expected `<pin>:TIMx_CHy`"),
            ("PC6:TIM3_CH1", "is used by the board"),
            ("PA8:TIM1_CH1", "is used by the board"),
            ("PB9:TIM3_CH1", "has no TIM3_CH1"),
            ("PB9:PWM", "is not a timer output"),
            ("XX:TIM17_CH1", "is not an MCU pin"),
        ] {
            let e = test_neopixel(&d, &mut fresh(), spec, &[]).unwrap_err();
            assert!(e.contains(want), "{spec}: {e}");
        }
        let e = test_neopixel(&d, &mut fresh(), "PB9:TIM17_CH1", &["PB9"]).unwrap_err();
        assert!(e.contains("is used by the board"), "{e}");
        // A test fan on the pin first: refused.
        let mut r = fresh();
        test_pwm_outputs(&d, &mut r, "PB9:TIM17_CH1", &[]).unwrap();
        assert!(test_neopixel(&d, &mut r, "PB9:TIM17_CH1", &[]).is_err());
    }

    #[test]
    fn boot_marker_takes_a_free_pin_only() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        test_pwm_outputs(&d, &mut r, "PB9:TIM17_CH1,PB8", &[]).unwrap();
        let s = boot_marker(&d, &mut r, "PB5", &[]).unwrap();
        assert!(s.contains("BOOT_MARKER: (u8, u8) = (1, 5)"), "{s}");
        assert!(
            r.inputs
                .iter()
                .filter(|i| i.pin == "PB5")
                .all(|i| !i.available)
        );
        for pin in ["PB9", "PC8", "PC6", "PC10", "PA13"] {
            let e = boot_marker(&d, &mut r, pin, &["PA13"]).unwrap_err();
            assert!(e.contains("used by the board"), "{pin}: {e}");
        }
    }

    #[test]
    fn test_pwm_outputs_replace_board_outputs() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        test_pwm_outputs(&d, &mut r, "PB9:TIM17_CH1:25000, PB8", &["PA13"]).unwrap();
        hw_pwm(&mut r, G0_RESERVED, false).unwrap();
        let held: Vec<&str> = r.held.iter().map(|p| p.sig.pin.as_str()).collect();
        // Heaters, the test fans, then the board's fans (parked, held).
        assert_eq!(held, ["PC9", "PC8", "PB9", "PB8", "PC6", "PC7", "PB15"]);
        assert_eq!((r.heaters, r.parked, pwm_outputs(&r).len()), (2, 3, 2));
        assert_eq!(
            r.hw_pwm,
            [
                Some(PwmChannel {
                    timer: 17,
                    channel: 1,
                    af: 2,
                    hz: 25_000
                }),
                None
            ]
        );
        // Board PWM outputs keep their safe level; the test pins are in it too.
        let safe = safe_levels(&r);
        for (p, n) in [(2, 6), (2, 7), (1, 15), (1, 9), (1, 8)] {
            assert!(safe.contains(&(p, n, false)), "{p} {n}");
        }
        assert!(render(&r).contains("pub const PWM_OUTPUT_COUNT: usize = 2;"));
        // The test pins' input slots are unavailable.
        for i in &r.inputs {
            if i.pin == "PB9" || i.pin == "PB8" {
                assert!(!i.available);
            }
        }
        let s = hw_pwm_render(&r);
        assert!(s.contains("(17, embassy_stm32::pac::TIM17, $p.TIM17, embassy_stm32::pac::timer::vals::OcmLimited::PWM_MODE1, true, pair, 25000, [(0, 0, false, 1, 9, 2)]"), "{s}");
        // Terminal paths: only the hardware pin goes back to GPIO.
        assert!(
            s.contains("pub fn hw_pwm_park() { crate::hal::pin_to_output(1, 9); }"),
            "{s}"
        );
        // Errors: used pins, unknown channels, entropy timer, too many.
        let fresh = || resources(&d, &[], None).unwrap();
        let e = test_pwm_outputs(&d, &mut fresh(), "PC6", &[]).unwrap_err();
        assert!(e.contains("used by the board"), "{e}");
        let e = test_pwm_outputs(&d, &mut fresh(), "PB9:TIM3_CH1", &[]).unwrap_err();
        assert!(e.contains("has no TIM3_CH1"), "{e}");
        // The driver bus pins (SKR: USART4 on PC10/PC11), even when the
        // board file does not reserve them.
        let mut nb = fresh();
        nb.driver_bus = Some(DriverBus {
            name: "TMC".into(),
            periph: "USART2".into(),
            wiring: BusWiring::Resistor {
                tx: "PB9".into(),
                rx: "PB5".into(),
            },
            driven: false,
        });
        for pin in ["PB9", "PB5"] {
            let e = test_pwm_outputs(&d, &mut nb.clone(), pin, &[]).unwrap_err();
            assert!(e.contains("used by the board"), "{pin}: {e}");
        }
        for pin in ["PC10", "PC11"] {
            let e = test_pwm_outputs(&d, &mut fresh(), pin, &[]).unwrap_err();
            assert!(e.contains("used by the board"), "{pin}: {e}");
        }
        let e = test_pwm_outputs(&d, &mut fresh(), "PB9,PB9", &[]).unwrap_err();
        assert!(e.contains("listed twice"), "{e}");
        let e = test_pwm_outputs(&d, &mut fresh(), "PB9:TIM17_CH1:5", &[]).unwrap_err();
        assert!(e.contains("outside"), "{e}");
        let mut r = fresh();
        test_pwm_outputs(&d, &mut r, "PB8:TIM16_CH1", &[]).unwrap();
        assert!(
            hw_pwm(&mut r, G0_RESERVED, false)
                .unwrap_err()
                .contains("entropy")
        );
        let e = test_pwm_outputs(&d, &mut fresh(), "PB9,PB8,PB5,PA9,PA10", &[]).unwrap_err();
        assert!(e.contains("expected 1 to 4"), "{e}");
    }

    #[test]
    fn skr_heaters_and_pwm_outputs_held_inactive() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let r = resources(&d, &[], None).unwrap();
        let held: Vec<&str> = r.held.iter().map(|p| p.sig.pin.as_str()).collect();
        // Every heater and PWM output in the board file is held.
        for res in &b.resources {
            if let ResourceKind::Heater(o) | ResourceKind::PwmOutput(o) = &res.kind {
                assert!(held.contains(&o.pin.as_str()), "{}", res.name);
            }
        }
        assert_eq!(held, ["PC9", "PC8", "PC6", "PC7", "PB15"]);
        assert_eq!(r.heaters, 2);
        assert_eq!(
            r.adc,
            [
                ("TH0".to_string(), "PA0".to_string()),
                ("THB".to_string(), "PC4".to_string())
            ]
        );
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
        let r = resources(&d, &[], None).unwrap();
        let v: Vec<(&str, &str)> = r
            .inputs
            .iter()
            .map(|i| (i.name.as_str(), i.pin.as_str()))
            .collect();
        assert_eq!(
            v[..8],
            [
                ("X-STOP", "PC0"),
                ("Y-STOP", "PC1"),
                ("Z-STOP", "PC2"),
                ("E0-STOP", "PC15"),
                ("PWR-DET", "PC12"),
                ("SD-DET", "PC3"),
                ("EXP1.3", "PD6"),
                ("EXP1.4", "PB8"),
            ]
        );
        assert_eq!(r.inputs[0].external_pull, Pull::Up);
        let n = d.input_table().len();
        assert!(n <= kiseki_board::MAX_INPUTS && v.len() == n);
        assert!(v.contains(&("Z-PROBE.2", "PC14")));
        assert!(render(&r).contains(&format!("pub const INPUT_COUNT: usize = {n};")));
        assert!(r.inputs.iter().all(|i| i.available));
    }

    #[test]
    fn status_pin_keeps_its_input_index_unavailable() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let plain = resources(&d, &[], None).unwrap();
        // IO.1 is PD5: as a build-time status pin it cannot also be an input.
        let st = resources(&d, &[], Some("PD5")).unwrap();
        assert_eq!(plain.inputs.len(), st.inputs.len());
        let i = st.inputs.iter().position(|p| p.pin == "PD5").unwrap();
        assert!(!st.inputs[i].available && plain.inputs[i].available);
        assert_eq!(st.inputs.iter().filter(|p| !p.available).count(), 1);
    }

    #[test]
    fn spare_output_pin_keeps_its_input_index_unavailable() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let plain = resources(&d, &[], None).unwrap();
        let spare = resources(&d, &["IO.1"], None).unwrap();
        assert_eq!(plain.inputs.len(), spare.inputs.len());
        let i = spare.inputs.iter().position(|p| p.name == "IO.1").unwrap();
        assert!(!spare.inputs[i].available && plain.inputs[i].available);
        assert!(render(&spare).contains("crate::hal::InputSlot::unavailable()"));
    }

    #[test]
    fn status_pin_checked_like_spare_pins() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        assert_eq!(status_pin(&d, "PD5").unwrap().pin, "PD5");
        // heater, pwm-output, output, stepper, TMC UART, USB, SWD, input, junk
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
        let mut r = resources(&d, &["IO.1"], None).unwrap();
        driver_table(&b, &mut r, &[], crate::chip::Family::G0).unwrap();
        let s = render(&r);
        assert!(s.contains("pub const MOTOR_COUNT: usize = 4;"));
        assert!(s.contains("[\"X\", \"Y\", \"Z\", \"E\"]"));
        assert!(s.contains("MotorPins::new($p.PB13, false, $p.PB12, false, $p.PB14, true)"));
        assert!(
            s.contains("out_pins { ($p:ident) => { [crate::hal::OutPin::new($p.PD5, false)] }")
        );
        assert!(!s.contains("PD8"));
        assert!(s.contains("($p.USART4, $p.PC11, $p.PC10)"));
    }

    #[test]
    fn ebb36_single_wire_bus_on_the_rx_pin() {
        let b = Board::load(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../configs/boards/btt-ebb36-v1.2.board.kdl"),
        )
        .unwrap();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        driver_table(&b, &mut r, &[], crate::chip::Family::G0).unwrap();
        let bus = r.driver_bus.clone().unwrap();
        assert_eq!(bus.periph, "USART2");
        assert_eq!(bus.wiring, BusWiring::HalfDuplexRx("PA15".into()));
        let s = render(&r);
        assert!(s.contains("($p.USART2, $p.PA15)"));
        assert_eq!(r.motors.len(), 1);
        assert_eq!(r.motors[0].driver_address, Some(0));
    }

    /// The EBB36's only motor unused: no entry uses the UART bus, so no
    /// `driver_uart!`/`DRIVER_BUS` is rendered (they would be dead code)
    /// and the bus pin idles with pull-up like any entry-less comm pin; with
    /// the motor in use it is the bus's, not idled.
    #[test]
    fn unused_driver_bus_pins_idle() {
        let b = Board::load(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../configs/boards/btt-ebb36-v1.2.board.kdl"),
        )
        .unwrap();
        let on = table(&b, &[], None, "", G0).unwrap();
        let (so, to) = (render(&on), driver_table_render(&on));
        assert!(so.contains("macro_rules! driver_uart"), "{so}");
        assert!(to.contains("; 0] = []"), "{to}");
        let off = table(&b, &["E"], None, "", G0).unwrap();
        let (so, to) = (render(&off), driver_table_render(&off));
        assert!(!so.contains("driver_uart"), "{so}");
        assert!(so.contains("DRIVER_BUS: &str = \"none\""), "{so}");
        assert!(
            to.contains("; 1] = [crate::drivers::idle($p.PA15)]"),
            "{to}"
        );
    }

    #[test]
    fn skr_driver_bus() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let r = resources(&d, &[], None).unwrap();
        assert_eq!(
            r.driver_bus,
            Some(DriverBus {
                name: "TMC-UART-BUS".into(),
                periph: "USART4".into(),
                wiring: BusWiring::Resistor {
                    tx: "PC10".into(),
                    rx: "PC11".into(),
                },
                driven: false,
            })
        );
        let addrs: Vec<_> = r.motors.iter().map(|m| m.driver_address).collect();
        assert_eq!(addrs, [Some(0), Some(2), Some(1), Some(3)]);
        assert_eq!(stm32g0_usart_irq("USART4"), Some("USART3_4_5_6_LPUART1"));
        assert_eq!(stm32g0_usart_irq("UART9"), None);
        assert_eq!(stm32g0_fdcan_irqs("FDCAN2").unwrap().0, "TIM16_FDCAN_IT0");
        assert_eq!(stm32g0_fdcan_irqs("CAN1"), None);
        assert_eq!(
            stm32f4_bxcan_irqs("STM32F446ZE", "CAN1").unwrap()[0],
            "CAN1_TX"
        );
        assert_eq!(stm32f4_bxcan_irqs("STM32F446ZE", "CAN2"), None);
        assert_eq!(stm32f4_bxcan_irqs("GD32F425RE", "CAN1"), None);
        assert_eq!(stm32f4_bxcan_irqs("STM32F103CB", "CAN1"), None);
    }

    fn eddy_probe_bus_g0(
        d: &kiseki_board::Device<'_>,
        spec: Option<&str>,
        r: &mut Resources,
    ) -> Result<Option<EddyProbeBus>, String> {
        eddy_probe_bus(d, spec, r, crate::chip::Family::G0)
    }

    /// The F103's eddy-probe bus (K-553): I2C2 by board bus or by its pins,
    /// with its interrupts and DMA channels; nothing else.
    #[test]
    fn eddy_probe_bus_on_the_f103_is_i2c2() {
        use crate::chip::Family;
        let b = sovol_toolhead_with("f1-i2c", &[], "");
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        let bus = eddy_probe_bus(&d, Some("I2C2-BUS"), &mut r, Family::F1)
            .unwrap()
            .unwrap();
        assert_eq!(
            (bus.periph.as_str(), bus.scl.as_str(), bus.sda.as_str()),
            ("I2C2", "PB10", "PB11")
        );
        assert_eq!(bus.board_index, Some(0));
        assert_eq!(
            stm32f1_i2c_parts(&bus.periph),
            Some(("I2C2_EV", "I2C2_ER", "DMA1_CH4", "DMA1_CH5"))
        );
        assert_eq!(stm32f1_i2c_parts("I2C1"), None);
        assert!(eddy_probe_bus(&d, Some("I2C1-BUS"), &mut r, Family::F1).is_err());
        // By pins (a board without the bus node; here the pins are the
        // board bus's, so used on-board).
        assert_eq!(i2c_for_pins(Family::F1, "PB10", "PB11"), Some("I2C2"));
        assert_eq!(i2c_for_pins(Family::F1, "PB11", "PB10"), None);
        assert_eq!(i2c_for_pins(Family::F1, "PB6", "PB7"), None);
        assert_eq!(i2c_for_pins(Family::G0, "PB6", "PB7"), Some("I2C1"));
        assert_eq!(i2c_for_pins(Family::H7, "PB10", "PB11"), None);
    }

    #[test]
    fn eddy_probe_bus_choices() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        // No option: no bus (no default bus since 2026-12-08).
        assert_eq!(eddy_probe_bus_g0(&d, None, &mut r).unwrap(), None);
        assert_eq!(eddy_probe_bus_g0(&d, Some(""), &mut r).unwrap(), None);
        assert_eq!(eddy_probe_bus_g0(&d, Some("off"), &mut r).unwrap(), None);
        let def = eddy_probe_bus_g0(&d, Some("I2C1-BUS"), &mut r)
            .unwrap()
            .unwrap();
        assert_eq!(
            (def.periph.as_str(), def.scl.as_str(), def.sda.as_str()),
            ("I2C1", "PB6", "PB7")
        );
        assert_eq!(def.board_index, Some(0));
        assert!(eddy_probe_bus_g0(&d, Some("I2C9-BUS"), &mut r).is_err());
        // EXP1 pins 4/5 (PB8/PB9): I2C1 AF6.
        let exp = eddy_probe_bus_g0(&d, Some("EXP1.4,EXP1.5"), &mut r)
            .unwrap()
            .unwrap();
        assert_eq!(
            (exp.periph.as_str(), exp.scl.as_str(), exp.sda.as_str()),
            ("I2C1", "PB8", "PB9")
        );
        assert!(
            r.inputs
                .iter()
                .filter(|i| i.pin == "PB8" || i.pin == "PB9")
                .all(|i| !i.available)
        );
        // EXP1 8/6 (TX1 PA9 / RX1 PA10): I2C1 too (DS13560 Rev 6 Table 13,
        // p. 56: PA9 I2C1_SCL AF6, PA10 I2C1_SDA AF6), the first-run wiring.
        let tx = eddy_probe_bus_g0(&d, Some("EXP1.8,EXP1.6"), &mut r)
            .unwrap()
            .unwrap();
        assert_eq!(tx.periph, "I2C1");
        assert_eq!((tx.scl.as_str(), tx.sda.as_str()), ("PA9", "PA10"));
        let b = tx.built().unwrap();
        assert_eq!((b.scl, b.sda), (0x09, 0x0A));
        // Swapped, no I2C function, power pin, on-board pin.
        assert!(eddy_probe_bus_g0(&d, Some("EXP1.5,EXP1.4"), &mut r).is_err());
        assert!(eddy_probe_bus_g0(&d, Some("IO.1,IO.2"), &mut r).is_err());
        assert!(eddy_probe_bus_g0(&d, Some("EXP1.1,EXP1.5"), &mut r).is_err());
        assert!(eddy_probe_bus_g0(&d, Some("@PB6,@PB7"), &mut r).is_err());
        // A spare output pin cannot also be the eddy probe bus.
        let mut r = resources(&d, &["EXP1.4"], None).unwrap();
        assert!(eddy_probe_bus_g0(&d, Some("EXP1.4,EXP1.5"), &mut r).is_err());
        assert_eq!(stm32g0_i2c("PB3", "PB4"), Some("I2C2"));
        assert_eq!(stm32g0_i2c_irq("I2C3"), Some("I2C2_3"));
    }

    #[test]
    fn accelerometer_on_the_ebb36_and_refusals() {
        let b = ebb36();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        let a = accelerometer(&d, "ADXL345", &mut r, Family::G0).unwrap();
        assert_eq!(
            (
                a.periph.as_deref().unwrap(),
                a.sck.as_str(),
                a.miso.as_str(),
                a.mosi.as_str(),
                a.cs.as_str()
            ),
            ("SPI2", "PB10", "PB2", "PB11", "PB12")
        );
        let s = accelerometer_render(&a, false);
        assert!(s.contains("spi: $p.SPI2, sck: $p.PB10, miso: $p.PB2, mosi: $p.PB11, cs: $p.PB12, tx: $p.DMA1_CH4, rx: $p.DMA1_CH5"), "{s}");
        assert!(s.contains("DMA1_CH4_7_DMA2_CH1_5_DMAMUX1_OVR =>"), "{s}");
        assert!(s.contains("pub const ACCEL_BUS: (&str, &str, &str, &str, &str) = (\"SPI2-BUS\", \"PB10\", \"PB2\", \"PB11\", \"PB12\");"), "{s}");
        assert_eq!(a.kind, kiseki_proto::AccelKind::Adxl345);
        assert!(
            s.contains("pub type AccelChip = kiseki_fw_support::adxl345::Adxl345;"),
            "{s}"
        );
        // Not an accelerometer, not on the board, another chip.
        let e = accelerometer(&d, "PT100", &mut r, Family::G0).unwrap_err();
        assert!(
            e.contains("no accelerometer `PT100`") && e.contains("ADXL345"),
            "{e}"
        );
        assert!(accelerometer(&d, "NOPE", &mut r, Family::G0).is_err());
        // The SKR has none.
        let s = skr();
        let d = s.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        let e = accelerometer(&d, "ADXL345", &mut r, Family::G0).unwrap_err();
        assert!(e.contains("the board has none"), "{e}");
        assert_eq!(
            spi_bus_accelerometer(&s, &r, Some("SPI1-BUS"), None),
            Ok(None)
        );
        // The pin table: the EBB36's SPI1 and SPI2, a mixed set refused.
        assert!(stm32g0_spi_fits("SPI1", "PA5", "PA6", "PA7"));
        assert!(stm32g0_spi_fits("SPI2", "PB10", "PB2", "PB11"));
        assert!(stm32g0_spi_fits("SPI3", "PC10", "PC11", "PC12"));
        assert!(!stm32g0_spi_fits("SPI1", "PB10", "PB2", "PB11"));
        assert!(!stm32g0_spi_fits("SPI2", "PB10", "PB11", "PB2"));
    }

    /// The Sovol Zero toolhead's LIS2DW12 on the F103's SPI2: its pins,
    /// the fixed DMA1 channels (RX 4, TX 5) with one vector each, the
    /// chip type; SPI1 (another DMA mapping) and the H7 refused.
    #[test]
    fn the_zero_toolhead_lis2dw12_on_the_f103_spi2() {
        let b = sovol_toolhead_with("accel-plain", &[], "");
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        assert_eq!(
            spi_bus_accelerometer(&b, &r, Some("SPI2-BUS"), Some("LIS2DW")),
            Ok(Some("LIS2DW".to_string()))
        );
        let a = accelerometer(&d, "LIS2DW", &mut r, Family::F1).unwrap();
        assert_eq!(a.kind, kiseki_proto::AccelKind::Lis2dw12);
        assert_eq!(
            (
                a.periph.as_deref().unwrap(),
                a.sck.as_str(),
                a.miso.as_str(),
                a.mosi.as_str(),
                a.cs.as_str()
            ),
            ("SPI2", "PB13", "PB14", "PB15", "PB12")
        );
        let s = accelerometer_render(&a, false);
        assert!(s.contains("spi: $p.SPI2, sck: $p.PB13, miso: $p.PB14, mosi: $p.PB15, cs: $p.PB12, tx: $p.DMA1_CH5, rx: $p.DMA1_CH4"), "{s}");
        assert!(
            s.contains("DMA1_CHANNEL4 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH4>; DMA1_CHANNEL5 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::DMA1_CH5>;"),
            "{s}"
        );
        assert!(!s.contains("DMAMUX"), "{s}");
        // With the eddy probe's I2C2 on the same channels (K-553): no DMA
        // in the parts, no interrupt bindings of its own.
        let sh = accelerometer_render(&a, true);
        assert!(
            sh.contains("cs: $p.PB12 }")
                && !sh.contains("DMA1_CH")
                && !sh.contains("bind_interrupts"),
            "{sh}"
        );
        assert!(
            s.contains("pub type AccelSpi = embassy_stm32::peripherals::SPI2;"),
            "{s}"
        );
        assert!(
            s.contains("pub type AccelChip = kiseki_fw_support::lis2dw12::Lis2dw12;"),
            "{s}"
        );
        // Not checked on the H7.
        let mut r = resources(&d, &[], None).unwrap();
        let e = accelerometer(&d, "LIS2DW", &mut r, Family::H7).unwrap_err();
        assert!(e.contains("STM32H7"), "{e}");
        // On SPI1 (remapped to PB3/PB4/PB5): a real F103 SPI, but its DMA
        // channels are not wired up.
        let b = sovol_toolhead_with(
            "accel-spi1",
            &[(
                "peripheral=\"SPI2\" sck=\"PB13\" miso=\"PB14\" mosi=\"PB15\"",
                "peripheral=\"SPI1\" sck=\"PB3\" miso=\"PB4\" mosi=\"PB5\"",
            )],
            "",
        );
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        let e = accelerometer(&d, "LIS2DW", &mut r, Family::F1).unwrap_err();
        assert!(e.contains("SPI2 only"), "{e}");
    }

    /// The SV06 ACE toolhead's LIS2DW12 on pins no F103 SPI has: the
    /// bit-banged bus, its parts the four pins alone (no SPI, no DMA
    /// channel, no interrupt), its input slots taken. The H7 stays refused.
    #[test]
    fn the_sv06_ace_toolhead_lis2dw12_on_a_bit_banged_bus() {
        let b = Board::load(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../configs/boards/sovol-sv06-ace-toolhead.board.kdl"
        ))
        .unwrap();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        assert_eq!(
            spi_bus_accelerometer(&b, &r, Some("ACCEL-SPI-BUS"), Some("LIS2DW")),
            Ok(Some("LIS2DW".to_string()))
        );
        let a = accelerometer(&d, "LIS2DW", &mut r, Family::F1).unwrap();
        assert_eq!(a.periph, None);
        let s = accelerometer_render(&a, false);
        assert!(
            s.contains(
                "cs: embassy_stm32::gpio::Output::new($p.PB8, embassy_stm32::gpio::Level::High"
            ) && s.contains("sck: embassy_stm32::gpio::Output::new($p.PB9,")
                && s.contains("mosi: embassy_stm32::gpio::Output::new($p.PB12,")
                && s.contains(
                    "miso: embassy_stm32::gpio::Input::new($p.PA10, embassy_stm32::gpio::Pull::Up)"
                )
                && s.contains("idle: []"),
            "{s}"
        );
        assert!(
            s.contains("pub type AccelChip = kiseki_fw_support::lis2dw12::Lis2dw12;")
                && s.contains("(\"ACCEL-SPI-BUS\", \"PB9\", \"PA10\", \"PB12\", \"PB8\")"),
            "{s}"
        );
        assert!(
            !s.contains("DMA") && !s.contains("AccelSpi") && !s.contains("bind_interrupts"),
            "{s}"
        );
        assert!(accelerometer(&d, "LIS2DW", &mut r, Family::H7).is_err());
    }

    /// The LIS2DW12 fixture board (the EBB36 with a LIS2DW12 for its
    /// ADXL345): the chip type the image's task takes; a kind no driver
    /// reads is refused naming the two that are.
    #[test]
    fn a_lis2dw12_accelerometer_renders_its_chip() {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../test-configs/boards/stm32g0b1-lis2dw-check.board.kdl"
        );
        let b = Board::load(p).unwrap();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        let a = accelerometer(&d, "LIS2DW", &mut r, Family::G0).unwrap();
        assert_eq!(a.kind, kiseki_proto::AccelKind::Lis2dw12);
        assert_eq!((a.periph.as_deref(), a.cs.as_str()), (Some("SPI2"), "PB12"));
        let s = accelerometer_render(&a, false);
        assert!(
            s.contains("pub type AccelChip = kiseki_fw_support::lis2dw12::Lis2dw12;"),
            "{s}"
        );
        let text = std::fs::read_to_string(p)
            .unwrap()
            .replace("kind=\"lis2dw12\"", "kind=\"mma8452\"");
        let dir = std::env::temp_dir().join(format!("kiseki-tables-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("stm32g0b1-other-accel.board.kdl");
        std::fs::write(&f, text).unwrap();
        let b = Board::load(&f).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        let e = accelerometer(&d, "LIS2DW", &mut r, Family::G0).unwrap_err();
        assert!(e.contains("`mma8452`") && e.contains("`lis2dw12`"), "{e}");
    }

    /// The SPI bus option picks the accelerometer: the EBB36's SPI2 carries
    /// the ADXL345, its SPI1 (the PT100 amplifier) nothing the firmware
    /// reads; no option, no accelerometer; the pin form on the
    /// accelerometer's wires is refused (the board bus by name); a bus with the
    /// board's SPI drivers on it as well is refused.
    #[test]
    fn spi_bus_option_selects_the_accelerometer() {
        let b = ebb36();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let r = resources(&d, &[], None).unwrap();
        let a = Some("ADXL345");
        assert_eq!(
            spi_bus_accelerometer(&b, &r, Some("SPI2-BUS"), a),
            Ok(Some("ADXL345".into()))
        );
        // The bus alone builds no accelerometer.
        assert_eq!(
            spi_bus_accelerometer(&b, &r, Some("SPI2-BUS"), None),
            Ok(None)
        );
        assert_eq!(
            spi_bus_accelerometer(&b, &r, Some("SPI2-BUS"), Some("off")),
            Ok(None)
        );
        // The sensor without its bus, on another, or on its wires as pins.
        for spi in [None, Some("SPI1-BUS"), Some("@PB10,@PB2,@PB11")] {
            let e = spi_bus_accelerometer(&b, &r, spi, a).unwrap_err();
            assert!(
                e.contains("the board bus by name") && e.contains("`SPI2-BUS`"),
                "{e}"
            );
        }
        // The same bus as the board's SPI drivers.
        let mut shared = r.clone();
        shared.driver_spi = Some(DriverSpiBus {
            name: "SPI2-BUS".into(),
            periph: Some("SPI2".into()),
            sck: "PB10".into(),
            miso: "PB2".into(),
            mosi: "PB11".into(),
        });
        let e = spi_bus_accelerometer(&b, &shared, Some("SPI2-BUS"), a).unwrap_err();
        assert!(e.contains("not shared"), "{e}");
    }

    #[test]
    fn a_declared_bus_nothing_drives_is_opened() {
        let b = ebb36();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        for (name, open) in [
            ("SPI1-BUS", "hardware($p.SPI1, $p.PA5, $p.PA6, $p.PA7)"),
            ("SPI2-BUS", "hardware($p.SPI2, $p.PB10, $p.PB2, $p.PB11)"),
        ] {
            let mut r = resources(&d, &[], None).unwrap();
            assert_eq!(select_driver_spi(&b, &mut r, Some(name)), Ok(vec![]));
            let bus = spi_bus_open(&b, &mut r, Some(name), false, crate::chip::Family::G0)
                .unwrap()
                .unwrap();
            assert!(spi_bus_open_render(&bus).contains(open), "{name}");
        }
        let mut r = resources(&d, &[], None).unwrap();
        // With the accelerometer's task, unset or `off`: nothing extra.
        for (spi, accel) in [
            (Some("SPI2-BUS"), true),
            (None, false),
            (Some("off"), false),
        ] {
            assert_eq!(
                spi_bus_open(&b, &mut r, spi, accel, crate::chip::Family::G0),
                Ok(None)
            );
        }
        assert!(
            spi_bus_open(&b, &mut r, Some("SPI9-BUS"), false, crate::chip::Family::G0).is_err()
        );
        // A driver bus the driver table routes a driver to is the driver
        // task's; without an SPI entry it is opened here.
        let b = octopus_h723();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        assert!(
            spi_bus_open(
                &b,
                &mut r.clone(),
                Some("SPI1-BUS"),
                false,
                crate::chip::Family::H7
            )
            .unwrap()
            .is_some()
        );
        let m = kiseki_board::build_options::parse_socket_modules("MOTOR3=tmc5160").unwrap();
        driver_table(&b, &mut r, &m, crate::chip::Family::H7).unwrap();
        assert_eq!(
            spi_bus_open(&b, &mut r, Some("SPI1-BUS"), false, crate::chip::Family::H7),
            Ok(None)
        );
    }

    #[test]
    fn precise_ring_bits_and_mirror_on_the_skr() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        let t = precise_ring_bits(&r, &[]).unwrap();
        // DIR on PB (12, 2, 4) and PC (5); STEP all on PB.
        assert!(t.contains("pub const DIR_PORTS: [u8; 2] = [1, 2];"), "{t}");
        // X: STEP PB13, DIR PB12 (port index 0).
        assert!(t.contains("[[0x00002000], "), "{t}");
        assert!(t.contains("[(0, 0, 0x00001000, 0x10000000), "), "{t}");
        // Z: DIR PC5 (port index 1).
        assert!(t.contains("(0, 1, 0x00000020, 0x00200000)"), "{t}");
        let m = step_mirror(&d, &mut r, "PB5,PB8,PB9", &[]).unwrap();
        assert!(
            m.contains("MIRROR_MARKER: Option<(u8, u8)> = Some((1, 5));"),
            "{m}"
        );
        assert!(m.contains("MIRROR_BITS: [u8; 4] = [9, 10, 0, 0];"), "{m}");
        assert!(
            m.contains("DIR_MIRROR_BITS: [u8; 4] = [0, 0, 0, 0];"),
            "{m}"
        );
        assert!(
            m.contains("MIRROR_PAIRS: [&[(u8, u8)]; STEP_PORTS.len()] = [&[(13, 8), (10, 9)]];"),
            "{m}"
        );
        assert!(
            m.contains("MIRROR_OUTPUTS: [(u8, u8, u8, u8); 2] = [(1, 8, 1, 13), (1, 9, 1, 10)];"),
            "{m}"
        );
        // Their input slots (EXP1 header pins) are no longer available.
        assert!(
            r.inputs
                .iter()
                .filter(|i| ["PB5", "PB8", "PB9"].contains(&i.pin.as_str()))
                .all(|i| !i.available)
        );
        // On another port than the STEP pin, a STEP pin, twice, too few.
        assert!(step_mirror(&d, &mut r, "PB5,PA1", &[]).is_err());
        assert!(step_mirror(&d, &mut r, "PB5,PB13", &[]).is_err());
        assert!(step_mirror(&d, &mut r, "PB5,PB8,PB8", &[]).is_err());
        assert!(step_mirror(&d, &mut r, "PB5,PB8", &["PB8"]).is_err());
        // Nothing named, an empty entry, `-/-`, more entries than motors.
        assert!(step_mirror(&d, &mut r, "-", &[]).is_err());
        assert!(step_mirror(&d, &mut r, "PB5,,PB8", &[]).is_err());
        assert!(step_mirror(&d, &mut r, "PB5,-/-", &[]).is_err());
        assert!(step_mirror(&d, &mut r, "-,-,-,-,-,PB8", &[]).is_err());
        // A marker alone is a mirror build.
        let m = step_mirror(&d, &mut r, "PB5", &[]).unwrap();
        assert!(
            m.contains("MIRROR_OUTPUTS: [(u8, u8, u8, u8); 0] = [];"),
            "{m}"
        );
    }

    /// K-650: the Sovol Zero's precise-dma rings are E (X STEP), D (X DIR,
    /// Y) and A (Z), as the simulator numbers them; an unused motor has no
    /// pins and takes no ring; the Octopus with every motor needs five
    /// ports; TIM5 and TIM8 are refused for PWM.
    #[test]
    fn precise_dma_rings_on_the_sovol_zero_and_the_octopus() {
        let b = board_file("sovol-zero-main");
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        let t = precise_dma(&r).unwrap();
        assert!(t.contains("DMA_RING_PORTS: [u8; 3] = [4, 3, 0];"), "{t}");
        assert!(
            t.contains("[Some((0, 1, false, 1, 7, false)), Some((1, 3, false, 1, 2, false)), Some((2, 5, false, 2, 4, false))]"),
            "{t}"
        );
        // Z unused: port A carries nothing.
        park_motors(&mut r, &["Z"]).unwrap();
        let t = precise_dma(&r).unwrap();
        assert!(t.contains("DMA_RING_PORTS: [u8; 2] = [4, 3];"), "{t}");
        assert!(t.ends_with(", None];\n"), "{t}");
        assert!(precise_dma_timers(&r).is_ok());
        r.hw_pwm[0] = Some(PwmChannel {
            timer: 8,
            channel: 1,
            af: 3,
            hz: 1000,
        });
        let e = precise_dma_timers(&r).unwrap_err();
        assert!(e.contains("TIM8") && e.contains("dead-man gate"), "{e}");
        // The Octopus with every motor driven: STEP and DIR over exactly
        // five ports (its image builds, `full/octopus-precise-dma`).
        let b = board_file("btt-octopus-v1.1-h723");
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        let t = precise_dma(&r).unwrap();
        assert!(t.contains("DMA_RING_PORTS: [u8; 5] = "), "{t}");
        assert_eq!(t.matches("Some((").count(), r.motors.len(), "{t}");
        // Six ports (slice 2 review finding 4): one motor's DIR moved to a
        // port no other STEP or DIR pin uses.
        let used: Vec<u8> = r
            .motors
            .iter()
            .flat_map(|m| [&m.step.pin, &m.dir.pin])
            .filter_map(|p| port_pin(p).map(|x| x.0))
            .collect();
        let free = (0u8..11).find(|p| !used.contains(p)).unwrap();
        r.motors[0].dir.pin = format!("P{}0", char::from(b'A' + free));
        let e = precise_dma(&r).unwrap_err();
        assert!(e.contains("on 6 GPIO ports"), "{e}");
        assert!(e.contains("at most 5"), "{e}");
        assert!(e.contains(&format!("P{}", char::from(b'A' + free))), "{e}");
    }

    /// The advertised precise-dma limit per board, as the build script
    /// derives it (`precise_dma_cross_port`, `step_ring::h7_dma`; the
    /// reversal rule of 2026-12-12): 21 when a driven motor has DIR on
    /// another port than STEP, 24 when every driven motor's DIR is on its
    /// STEP's port.
    #[test]
    fn precise_dma_limit_per_board() {
        use crate::step::StepEdges;
        let on = |board: &str, park: &[&str], edges: StepEdges| {
            let b = board_file(board);
            let d = b.resolve(&DeviceChoices::default()).unwrap();
            let mut r = resources(&d, &[], None).unwrap();
            park_motors(&mut r, park).unwrap();
            let driven = r.motors.iter().filter(|m| !m.unused).count() as u32;
            let cross = precise_dma_cross_port(&r);
            (
                cross,
                crate::step_ring::h7_dma(driven, cross, edges).steps_per_tick,
            )
        };
        let both = |board: &str, park: &[&str]| on(board, park, StepEdges::Both);
        let limit = |board: &str, park: &[&str]| on(board, park, StepEdges::Rising);
        // The Sovol Zero main: X STEP PE1, DIR PD7.
        assert_eq!(limit("sovol-zero-main", &[]), (true, 21));
        // Without X: Y and Z have DIR on their STEP's port.
        assert_eq!(limit("sovol-zero-main", &["X"]), (false, 24));
        // Manta M8P V2.0: M6 (STEP PG9, DIR PD7) is cross-port.
        assert_eq!(limit("btt-manta-m8p-v2.0", &[]), (true, 21));
        assert_eq!(limit("btt-manta-m8p-v2.0", &["M6"]), (false, 24));
        // Both edges: the reversal rule for the Zero, the cost model for
        // boards that drive six motors or more.
        assert_eq!(both("sovol-zero-main", &[]), (true, 42));
        assert_eq!(both("sovol-zero-main", &["X"]), (false, 48));
        assert_eq!(both("btt-octopus-v1.1-h723", &[]), (true, 21));
        // Octopus V1.1 H723: MOTOR2, 3, 5 and 7 are cross-port.
        assert_eq!(limit("btt-octopus-v1.1-h723", &[]), (true, 21));
        assert_eq!(
            limit(
                "btt-octopus-v1.1-h723",
                &["MOTOR2", "MOTOR3", "MOTOR5", "MOTOR7"]
            ),
            (false, 24)
        );
    }

    /// K-631: the Sovol Zero main board has its STEP pins on three ports
    /// (X PE1, Y PD3, Z PA5) and DIR pins on two (X PD7, Y PD2, Z PA4):
    /// each mirror is on its own pin's port, the pairs per STEP port.
    #[test]
    fn mirrors_on_several_step_ports_on_the_sovol_zero() {
        let b = board_file("sovol-zero-main");
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        // STEP ports A (Z), D (Y), E (X).
        assert_eq!(step_ports(&r), vec![0, 3, 4]);
        let m = step_mirror(&d, &mut r, "PC9,-/PD9,PD8/PD10,PA8/PA9", &[]).unwrap();
        assert!(
            m.contains("MIRROR_MARKER: Option<(u8, u8)> = Some((2, 9));"),
            "{m}"
        );
        assert!(m.contains("MIRROR_BITS: [u8; 3] = [0, 9, 9];"), "{m}");
        assert!(
            m.contains("DIR_MIRROR_BITS: [u8; 3] = [10, 11, 10];"),
            "{m}"
        );
        // Port A: Z STEP PA5 -> PA8; port D: Y STEP PD3 -> PD8; port E: none.
        assert!(
            m.contains(
                "MIRROR_PAIRS: [&[(u8, u8)]; STEP_PORTS.len()] = [&[(5, 8)], &[(3, 8)], &[]];"
            ),
            "{m}"
        );
        assert!(
            m.contains(
                "MIRROR_OUTPUTS: [(u8, u8, u8, u8); 5] = [(3, 9, 3, 7), (3, 8, 3, 3), (3, 10, 3, 2), (0, 8, 0, 5), (0, 9, 0, 4)];"
            ),
            "{m}"
        );
        // X STEP (PE1) has no free port-E pin: PD8 is on the wrong port.
        let e = step_mirror(&d, &mut r, "-,PD8", &[]).unwrap_err();
        assert!(e.contains("must be on that motor's STEP port (PE"), "{e}");
        // A DIR mirror on another port than its DIR pin.
        let e = step_mirror(&d, &mut r, "-,-,-,-/PD8", &[]).unwrap_err();
        assert!(e.contains("DIR port (PA"), "{e}");
        // No marker, one STEP mirror.
        let m = step_mirror(&d, &mut r, "-,-,PD8", &[]).unwrap();
        assert!(m.contains("MIRROR_MARKER: Option<(u8, u8)> = None;"), "{m}");
    }

    /// K-774: a precise-ring image's STEP mirror may be on another STEP
    /// port (decision 7: X STEP on PA10, EXP1.3, in port A's word):
    /// crankyfrank's mirrors plus PA10 parse to the list
    /// `precise_ring_bits` takes; the cross-port mirror has no
    /// `MIRROR_BITS` entry and no pair, and its output follows PE1. Off
    /// the STEP ports it is still refused, and without `any_step_port`
    /// it is refused as before.
    #[test]
    fn precise_ring_step_mirror_on_another_step_port() {
        let b = board_file("sovol-zero-main");
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let r0 = resources(&d, &[], None).unwrap();
        let spec = "PC9,PA10/PD10,PD8/PD9,PA8/PA9";
        let mut r = r0.clone();
        let e = step_mirror(&d, &mut r, spec, &[]).unwrap_err();
        assert!(e.contains("must be on that motor's STEP port (PE"), "{e}");
        let mut r = r0.clone();
        let (m, list) = step_mirror_with(&d, &mut r, spec, &[], true).unwrap();
        assert_eq!(
            list,
            vec![
                (0, false, "PA10".to_string()),
                (0, true, "PD10".to_string()),
                (1, false, "PD8".to_string()),
                (1, true, "PD9".to_string()),
                (2, false, "PA8".to_string()),
                (2, true, "PA9".to_string()),
            ]
        );
        assert!(m.contains("MIRROR_BITS: [u8; 3] = [0, 9, 9];"), "{m}");
        assert!(
            m.contains(
                "MIRROR_PAIRS: [&[(u8, u8)]; STEP_PORTS.len()] = [&[(5, 8)], &[(3, 8)], &[]];"
            ),
            "{m}"
        );
        assert!(m.contains("(0, 10, 4, 1), (3, 10, 3, 7)"), "{m}");
        let pins: Vec<(usize, bool, &str)> =
            list.iter().map(|(a, b, c)| (*a, *b, c.as_str())).collect();
        let t = precise_ring_bits(&r, &pins).unwrap();
        assert!(
            t.contains(
                "RING_STEP_WORDS: [[u32; 3]; 3] = [[0x00000400, 0x00000000, 0x00000002], \
                 [0x00000000, 0x00000108, 0x00000000], [0x00000120, 0x00000000, 0x00000000]];"
            ),
            "{t}"
        );
        // PC9 is no STEP port of the image.
        let mut r = r0.clone();
        let e = step_mirror_with(&d, &mut r, "-,PC9", &[], true).unwrap_err();
        assert!(
            e.contains("must be on a STEP port of this image (PA, PD, PE)"),
            "{e}"
        );
    }

    /// K-765: precise-ring's per-port STEP words. The Sovol Zero: STEP
    /// ports A (Z), D (Y), E (X), DIR ports A and D (X's DIR on D, its
    /// STEP on E); X's STEP mirror on PA10 goes in port A's word
    /// (decision 7); a mirror off the STEP ports is refused; crankyfrank's
    /// STEP and DIR mirrors all in the ring's words.
    #[test]
    fn precise_ring_bits_on_the_zero_octopus_and_manta() {
        let b = board_file("sovol-zero-main");
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let r = resources(&d, &[], None).unwrap();
        let t = precise_ring_bits(&r, &[]).unwrap();
        assert!(t.contains("pub const DIR_PORTS: [u8; 2] = [0, 3];"), "{t}");
        assert!(
            t.contains(
                "RING_STEP_WORDS: [[u32; 3]; 3] = [[0x00000000, 0x00000000, 0x00000002], \
                 [0x00000000, 0x00000008, 0x00000000], [0x00000020, 0x00000000, 0x00000000]];"
            ),
            "{t}"
        );
        assert!(
            t.contains(
                "RING_BITS: [(u8, u8, u32, u32); 3] = [(2, 1, 0x00000080, 0x00800000), \
                 (1, 1, 0x00000004, 0x00040000), (0, 0, 0x00000010, 0x00100000)];"
            ),
            "{t}"
        );
        let t = precise_ring_bits(&r, &[(0, false, "PA10")]).unwrap();
        assert!(
            t.contains("= [[0x00000400, 0x00000000, 0x00000002], "),
            "{t}"
        );
        let e = precise_ring_bits(&r, &[(0, false, "PC9")]).unwrap_err();
        assert!(
            e.contains("must be on a STEP port of this image (PA, PD, PE)"),
            "{e}"
        );
        assert!(precise_ring_bits(&r, &[(5, false, "PA10")]).is_err());
        // Review finding 3: crankyfrank's mirrors (`configs/machines/
        // crankyfrank.kdl`: Z STEP/DIR PA8/PA9, Y PD8/PD9, X DIR PD10)
        // plus X STEP on PA10 (decision 7). The pins are free on the board
        // (`step_mirror`, the same spec without X STEP); the ring's words
        // carry them all: STEP mirrors in the STEP words, DIR mirrors in
        // both DIR words of their motor, set or reset with DIR.
        let mut rm = r.clone();
        step_mirror(&d, &mut rm, "PC9,-/PD10,PD8/PD9,PA8/PA9", &[]).unwrap();
        let crankyfrank = [
            (2, false, "PA8"),
            (2, true, "PA9"),
            (1, false, "PD8"),
            (1, true, "PD9"),
            (0, true, "PD10"),
            (0, false, "PA10"),
        ];
        let t = precise_ring_bits(&r, &crankyfrank).unwrap();
        assert!(
            t.contains(
                "RING_STEP_WORDS: [[u32; 3]; 3] = [[0x00000400, 0x00000000, 0x00000002], \
                 [0x00000000, 0x00000108, 0x00000000], [0x00000120, 0x00000000, 0x00000000]];"
            ),
            "{t}"
        );
        assert!(
            t.contains(
                "RING_BITS: [(u8, u8, u32, u32); 3] = [(2, 1, 0x00000480, 0x04800000), \
                 (1, 1, 0x00000204, 0x02040000), (0, 0, 0x00000210, 0x02100000)];"
            ),
            "{t}"
        );
        // A DIR mirror off the motor's DIR port (X's DIR is on D).
        let e = precise_ring_bits(&r, &[(0, true, "PA10")]).unwrap_err();
        assert!(e.contains("must be on that motor's DIR port (PD"), "{e}");
        // Without X: X's slot all zero, two STEP ports.
        let mut r2 = r.clone();
        park_motors(&mut r2, &["X"]).unwrap();
        let t = precise_ring_bits(&r2, &[]).unwrap();
        assert!(t.contains("[[0x00000000, 0x00000000], "), "{t}");
        assert!(t.contains("[(0, 0, 0, 0), "), "{t}");
        assert!(precise_ring_bits(&r2, &[(0, false, "PA10")]).is_err());
        assert!(precise_ring_bits(&r2, &[(0, true, "PD10")]).is_err());

        // The Manta: five STEP ports B, C, D, E, G; M6 STEP PG9 (port
        // index 4), DIR PD7 (DIR port index 2).
        let b = board_file("btt-manta-m8p-v2.0");
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let r = resources(&d, &[], None).unwrap();
        assert_eq!(step_ports(&r), vec![1, 2, 3, 4, 6]);
        let t = precise_ring_bits(&r, &[]).unwrap();
        assert!(t.contains("RING_STEP_WORDS: [[u32; 5]; 8] = "), "{t}");
        assert!(t.contains("(4, 2, 0x00000080, 0x00800000)"), "{t}");
        // The Octopus: four STEP ports; two more make six, refused.
        let b = board_file("btt-octopus-v1.1-h723");
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        let t = precise_ring_bits(&r, &[]).unwrap();
        assert!(t.contains("RING_STEP_WORDS: [[u32; 4]; "), "{t}");
        let used: Vec<u8> = r
            .motors
            .iter()
            .flat_map(|m| [&m.step.pin, &m.dir.pin])
            .filter_map(|p| port_pin(p).map(|x| x.0))
            .collect();
        let free: Vec<u8> = (0u8..11).filter(|p| !used.contains(p)).take(2).collect();
        r.motors[0].step.pin = format!("P{}0", char::from(b'A' + free[0]));
        let t = precise_ring_bits(&r, &[]).unwrap();
        assert!(t.contains("RING_STEP_WORDS: [[u32; 5]; "), "{t}");
        r.motors[1].step.pin = format!("P{}0", char::from(b'A' + free[1]));
        let e = precise_ring_bits(&r, &[]).unwrap_err();
        assert!(
            e.contains("at most 5 STEP ports; STEP pins are on 6"),
            "{e}"
        );
    }

    /// Review of ksk-ve3r, finding 2: the JTAG-only pins (PA15, PB3, PB4)
    /// are released by the F1 image and may carry anything; SWD's PA13 and
    /// PA14 stay with the debug port and are refused for every use.
    #[test]
    fn f1_jtag_pins_are_usable_and_swd_pins_refused() {
        let jtag = sovol_toolhead_with(
            "f1-jtag",
            &[],
            "stepper \"J\" connector=\"J\" {\n    step \"PB4\"\n    dir \"PB3\"\n    enable \"PA15\" active-low=#true\n}\n\
             heater \"HE0\" pin=\"PA1\" active-low=#false\n",
        );
        let d = jtag.resolve(&DeviceChoices::default()).unwrap();
        assert!(f1_swd_pin_users(&d, Some("PC13"), &[]).is_empty());
        assert_eq!(
            f1_swd_pin_users(&d, Some("PA13"), &["PA14", "PB5"]),
            ["the status LED (PA13)", "spare pin PA14"]
        );
        // A board file without `swd` (so no pin conflict in the board
        // check) and a heater on SWCLK.
        let swd = sovol_toolhead_with(
            "f1-swd",
            &[("    swd swdio=\"PA13\" swclk=\"PA14\"\n", "")],
            "heater \"HE0\" pin=\"PA14\" active-low=#false\n",
        );
        let d = swd.resolve(&DeviceChoices::default()).unwrap();
        assert_eq!(
            f1_swd_pin_users(&d, Some("PC13"), &[]),
            ["heater `HE0` (PA14)"]
        );
    }

    /// ksk-fxtx: the toolhead's resources from the stock setup reach the
    /// tables (motor, heater, fans, thermistor ADC, endstop), and its
    /// extruder driver's own line PA12 is built on the F1 (K-639) and the
    /// H7, refused on the G0 (accepted there once the motor is unused) and
    /// on the F1 on any pin but PA12.
    #[test]
    fn f1_toolhead_resources_and_its_socket_line() {
        let b = sovol_toolhead_with("f1-toolhead", &[], "");
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], Some("PC13")).unwrap();
        assert_eq!(r.motors.len(), 1);
        let e = &r.motors[0];
        assert_eq!(
            (e.name.as_str(), e.comm_pin.as_deref()),
            ("E", Some("PA12"))
        );
        assert_eq!(r.adc, [("TH".to_string(), "PA5".to_string())]);
        assert_eq!(r.heaters, 1);
        let held: Vec<&str> = r.held.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(held, ["HE", "PART-FAN", "HOTEND-FAN"]);
        assert!(
            r.inputs
                .iter()
                .any(|i| i.name == "X-STOP" && i.pin == "PA10")
        );
        // PA12 is TIM1_ETR: the F1 builds this line (K-639); the G0 none.
        assert!(socket_lines(&r, "STM32F103CB").is_ok());
        let g0 = socket_lines(&r, "STM32G0B1RE").unwrap_err();
        assert!(
            g0.contains("E (PA12)") && g0.contains("unused-motors \"E\""),
            "{g0}"
        );
        assert!(socket_lines(&r, "STM32H723ZG").is_ok());
        park_motors(&mut r, &["E"]).unwrap();
        assert!(socket_lines(&r, "STM32G0B1RE").is_ok());
        // On any other pin the F1 refuses the line.
        let b = sovol_toolhead_with(
            "f1-toolhead-line-pb5",
            &[("comm-pin \"PA12\"", "comm-pin \"PB5\"")],
            "",
        );
        let d2 = b.resolve(&DeviceChoices::default()).unwrap();
        let r2 = resources(&d2, &[], Some("PC13")).unwrap();
        let e = socket_lines(&r2, "STM32F103CB").unwrap_err();
        assert!(
            e.contains("E (PB5)")
                && e.contains("one, on PA12")
                && e.contains("unused-motors \"E\""),
            "{e}"
        );
        // With more than one motor the F1 suggests `unused-motors` as any
        // chip does: the image passes its stack frame check with the
        // motors unused (fw/README.md "Sovol SV08 boards").
        let mut r3 = resources(&d2, &[], Some("PC13")).unwrap();
        let mut second = r3.motors[0].clone();
        second.name = "E2".into();
        second.comm_pin = Some("PB6".into());
        r3.motors.push(second);
        let e = socket_lines(&r3, "STM32F103CB").unwrap_err();
        assert!(
            e.contains("E (PB5), E2 (PB6)")
                && e.contains("one, on PA12")
                && !e.contains("does not help")
                && !e.contains("stack frame")
                && e.contains("unused-motors \"E,E2\""),
            "{e}"
        );
        // Nothing on the SWD pins.
        assert!(f1_swd_pin_users(&d, Some("PC13"), &[]).is_empty());
        // A USB link added to the board is refused by the loader: PA11 and
        // PA12 are the extruder's enable and its driver's line.
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../configs/boards/sovol-zero-toolhead.board.kdl"
        );
        let text = std::fs::read_to_string(p).unwrap()
            + "link \"usb\" {\n    usb dp=\"PA12\" dm=\"PA11\"\n}\n";
        let dir = std::env::temp_dir().join(format!("kiseki-tables-usb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("f1-toolhead-usb.board.kdl");
        std::fs::write(&f, text).unwrap();
        let e = format!("{}", Board::load(&f).unwrap_err());
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            e.contains("PA11 is used by link `usb` dm and E.enable")
                && e.contains("PA12 is used by link `usb` dp and E.comm"),
            "{e}"
        );
    }

    /// Bench pin options on a board without `swd` (review finding 4).
    #[test]
    fn f1_swd_option_pins_refused() {
        for (o, s) in [
            ("test-pwm-outputs", "PA13"),
            ("test-pwm-outputs", "PB0:TIM3_CH3,PA14"),
            ("test-neopixel", "PA14:TIM2_CH2[8]"),
            ("step-mirror", "PB5,PA13,PB9"),
        ] {
            let e = f1_swd_option_pins(o, s).unwrap_err();
            assert!(e.contains(o) && e.contains("SWD"), "{e}");
        }
        for s in ["PA1", "PA130", "PB13,PA15,PB3:TIM2_CH1[8]", ""] {
            assert!(f1_swd_option_pins("test-pwm-outputs", s).is_ok(), "{s}");
        }
    }

    /// ksk-nadl: the F1's hardware SPI buses are checked against its own
    /// table (RM0008 Table 56), one entry per SPI1 remap setting.
    #[test]
    fn f1_spi_table() {
        use crate::chip::Family;
        let (t, name) = spi_table(Family::F1);
        assert_eq!(name, "STM32F103_SPI");
        let fits = |p: &str, k: &str, i: &str, o: &str| {
            t.iter().any(|(tp, tk, ti, to)| {
                *tp == p && tk.contains(&k) && ti.contains(&i) && to.contains(&o)
            })
        };
        assert!(fits("SPI1", "PA5", "PA6", "PA7"));
        assert!(fits("SPI1", "PB3", "PB4", "PB5"));
        assert!(fits("SPI2", "PB13", "PB14", "PB15"));
        // Mixed remap settings, the high-density parts' SPI3, the G0's SPI2
        // pins.
        assert!(!fits("SPI1", "PA5", "PB4", "PA7"));
        assert!(!fits("SPI3", "PB3", "PB4", "PB5"));
        assert!(!fits("SPI2", "PB10", "PB2", "PB11"));
        assert_eq!(spi_table(Family::G0).1, "STM32G0B1_SPI");
        assert_eq!(spi_table(Family::H7).1, "STM32H723_SPI");
    }

    /// ksk-nadl: a board spi-bus on the F1, opened by the `spi-bus` option:
    /// accepted on the F1's pin sets (hardware or bit-banged), refused on pins
    /// no F1 SPI serves (with the table named) and on the SWD pins.
    #[test]
    fn f1_spi_bus_accepted_and_refused() {
        use crate::chip::Family;
        let open = |extra: &str, name: &str| {
            // PA5 and PA6 (the thermistor and the hotend fan) freed for
            // SPI1's first pin set.
            let b = sovol_toolhead_with(
                &format!("f1-spi-{name}"),
                &[
                    ("thermistor \"TH\" pin=\"PA5\" pullup-ohm=10000\n", ""),
                    (
                        "pwm-output \"HOTEND-FAN\" pin=\"PA6\"",
                        "pwm-output \"HOTEND-FAN\" pin=\"PC6\"",
                    ),
                ],
                extra,
            );
            let d = b.resolve(&DeviceChoices::default()).unwrap();
            let mut r = resources(&d, &[], None).unwrap();
            assert_eq!(select_driver_spi(&b, &mut r, Some(name)), Ok(vec![]));
            spi_bus_open(&b, &mut r, Some(name), false, Family::F1)
        };
        for (extra, render) in [
            (
                "spi-bus \"S1\" peripheral=\"SPI1\" sck=\"PA5\" miso=\"PA6\" mosi=\"PA7\"\n",
                "hardware($p.SPI1, $p.PA5, $p.PA6, $p.PA7)",
            ),
            (
                "spi-bus \"S1\" peripheral=\"SPI1\" sck=\"PB3\" miso=\"PB4\" mosi=\"PB5\"\n",
                "hardware($p.SPI1, $p.PB3, $p.PB4, $p.PB5)",
            ),
            (
                "spi-bus \"S1\" peripheral=\"none\" sck=\"PC0\" miso=\"PC1\" mosi=\"PC2\"\n",
                "gpio($p.PC0, $p.PC1, $p.PC2)",
            ),
        ] {
            let bus = open(extra, "S1").unwrap().unwrap();
            assert!(spi_bus_open_render(&bus).contains(render), "{extra}");
        }
        // The board's own SPI2.
        let bus = open("", "SPI2-BUS").unwrap().unwrap();
        assert!(spi_bus_open_render(&bus).contains("hardware($p.SPI2, $p.PB13, $p.PB14, $p.PB15)"));
        // Mixed SPI1 remap settings, the high-density parts' SPI3 and the
        // H7/G0-only SPI3 pins.
        for extra in [
            "spi-bus \"S1\" peripheral=\"SPI1\" sck=\"PA5\" miso=\"PB4\" mosi=\"PA7\"\n",
            "spi-bus \"S1\" peripheral=\"SPI3\" sck=\"PB3\" miso=\"PB4\" mosi=\"PB5\"\n",
            "spi-bus \"S1\" peripheral=\"SPI3\" sck=\"PC10\" miso=\"PC11\" mosi=\"PC12\"\n",
        ] {
            let e = open(extra, "S1").unwrap_err();
            assert!(
                e.contains("STM32F103_SPI") && e.contains("peripheral=\"none\""),
                "{e}"
            );
        }
        // A bit-banged bus on SWCLK: refused on the F1 only. The board file
        // has no `swd` here, so its own pin check lets the bus through.
        let swd_bus = "spi-bus \"S1\" peripheral=\"none\" sck=\"PA14\" miso=\"PC1\" mosi=\"PC2\"\n";
        let b = sovol_toolhead_with(
            "f1-spi-swd",
            &[("    swd swdio=\"PA13\" swclk=\"PA14\"\n", "")],
            swd_bus,
        );
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        let e = spi_bus_open(&b, &mut r, Some("S1"), false, Family::F1).unwrap_err();
        assert!(e.contains("PA14") && e.contains("SWD"), "{e}");
        let mut r = resources(&d, &[], None).unwrap();
        assert!(spi_bus_open(&b, &mut r, Some("S1"), false, Family::G0).is_ok());
    }

    /// ksk-nadl: the pins a bus option names, by board bus or as pins, and
    /// the F1's SWD refusal over them.
    #[test]
    fn f1_bus_option_pins_and_swd() {
        let b = sovol_toolhead_with(
            "f1-bus-pins",
            &[("    swd swdio=\"PA13\" swclk=\"PA14\"\n", "")],
            "",
        );
        assert_eq!(
            bus_option_pins(&b, "spi-bus", Some("SPI2-BUS")).unwrap(),
            ["PB13", "PB14", "PB15"]
        );
        assert_eq!(
            bus_option_pins(&b, "i2c-bus", Some("I2C2-BUS")).unwrap(),
            ["PB10", "PB11"]
        );
        let pins = bus_option_pins(&b, "i2c-bus", Some("@PA13,@PA14")).unwrap();
        assert_eq!(pins, ["PA13", "PA14"]);
        let e = f1_swd_bus_pins("i2c-bus `@PA13,@PA14`", &pins).unwrap_err();
        assert!(e.contains("PA13") && e.contains("SWD"), "{e}");
        assert!(
            f1_swd_bus_pins(
                "spi-bus `SPI2-BUS`",
                &bus_option_pins(&b, "spi-bus", Some("SPI2-BUS")).unwrap()
            )
            .is_ok()
        );
        for none in [None, Some(""), Some("off")] {
            assert!(bus_option_pins(&b, "spi-bus", none).unwrap().is_empty());
        }
        assert!(bus_option_pins(&b, "spi-bus", Some("@PA13,nope")).is_err());
    }

    // ------------------------------------------------------------ driver table

    fn board_file(name: &str) -> Board {
        Board::load(format!(
            "{}/../../configs/boards/{name}.board.kdl",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    /// A board file edited in a temporary file of its own.
    fn board_edited(base: &str, test: &str, edits: &[(&str, &str)]) -> Board {
        let mut text = std::fs::read_to_string(format!(
            "{}/../../configs/boards/{base}.board.kdl",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        for (a, b) in edits {
            assert!(text.contains(a), "{test}: `{a}` not in {base}");
            text = text.replacen(a, b, 1);
        }
        let dir = std::env::temp_dir().join(format!("kiseki-dt-{test}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join(format!("{test}.board.kdl"));
        std::fs::write(&f, text).unwrap();
        let b = Board::load(&f).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        b
    }

    /// `resources` -> `park_motors` -> `select_driver_spi` -> `driver_spi`
    /// -> `driver_table`, as build.rs runs them.
    fn table(
        b: &Board,
        unused: &[&str],
        spi: Option<&str>,
        modules: &str,
        family: crate::chip::Family,
    ) -> Result<Resources, String> {
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None)?;
        park_motors(&mut r, unused)?;
        select_driver_spi(b, &mut r, spi)?;
        driver_spi(&mut r, family)?;
        let m = kiseki_board::build_options::parse_socket_modules(modules)?;
        driver_table(b, &mut r, &m, family)?;
        Ok(r)
    }

    fn entries(r: &Resources) -> Vec<Option<(kiseki_proto::DriverKind, u8, Route)>> {
        r.motors
            .iter()
            .map(|m| m.driver.map(|e| (e.kind, e.address, e.route)))
            .collect()
    }

    use crate::chip::Family::{F1, F4, G0, H7};
    use kiseki_proto::DriverKind::{Tmc2209 as T2209, Tmc5160 as T5160};

    /// The SKR's and the EBB36's soldered TMC2209s: all on the UART bus,
    /// with their board addresses; the rendered constants pinned.
    #[test]
    fn driver_table_soldered_uart() {
        let r = table(&skr(), &[], None, "", G0).unwrap();
        assert_eq!(
            entries(&r),
            vec![
                Some((T2209, 0, Route::Uart)),
                Some((T2209, 2, Route::Uart)),
                Some((T2209, 1, Route::Uart)),
                Some((T2209, 3, Route::Uart)),
            ]
        );
        let s = driver_table_render(&r);
        assert!(s.contains("pub const DRIVER: [Option<(kiseki_proto::DriverKind, u8)>; MOTOR_COUNT] = [Some((kiseki_proto::DriverKind::Tmc2209, 0)), Some((kiseki_proto::DriverKind::Tmc2209, 2)), Some((kiseki_proto::DriverKind::Tmc2209, 1)), Some((kiseki_proto::DriverKind::Tmc2209, 3))];"), "{s}");
        assert!(s.contains("pub const DRIVER_ROUTE: [kiseki_fw_support::driver_route::Route; MOTOR_COUNT] = [kiseki_fw_support::driver_route::Route::Uart, kiseki_fw_support::driver_route::Route::Uart, kiseki_fw_support::driver_route::Route::Uart, kiseki_fw_support::driver_route::Route::Uart];"), "{s}");
        // an unused motor has no entry
        let r = table(&skr(), &["E"], None, "", G0).unwrap();
        assert_eq!(entries(&r)[3], None);
        let r = table(&board_file("btt-ebb36-v1.2"), &[], None, "", G0).unwrap();
        assert_eq!(entries(&r), vec![Some((T2209, 0, Route::Uart))]);
    }

    /// The Manta's sockets: a TMC2209 module on its line, a TMC5160 module
    /// on the image's (bit-banged) SPI bus, an address; a socket without a
    /// module and an unused motor have none. The Octopus alike on its
    /// hardware SPI1.
    #[test]
    fn driver_table_socket_modules() {
        let b = board_file("btt-manta-m8p-v2.0");
        let r = table(
            &b,
            &["M8"],
            Some("MOT-SPI-BUS"),
            "M1=tmc2209,M2=tmc5160,M5=tmc2209@1",
            H7,
        )
        .unwrap();
        assert_eq!(
            entries(&r),
            vec![
                Some((T2209, 0, Route::Line)),
                Some((T5160, 0, Route::Spi)),
                None,
                None,
                Some((T2209, 1, Route::Line)),
                None,
                None,
                None,
            ]
        );
        let s = driver_table_render(&r);
        assert!(s.contains("[Some((kiseki_proto::DriverKind::Tmc2209, 0)), Some((kiseki_proto::DriverKind::Tmc5160, 0)), None, None, Some((kiseki_proto::DriverKind::Tmc2209, 1)), None, None, None]"), "{s}");
        assert!(s.contains("Route::Line, kiseki_fw_support::driver_route::Route::Spi, kiseki_fw_support::driver_route::Route::None,"), "{s}");
        // TMC2209 modules need no SPI bus
        let r = table(&b, &[], None, "M1=tmc2209,M2=tmc2209", H7).unwrap();
        assert_eq!(entries(&r)[1], Some((T2209, 0, Route::Line)));
        // no modules: no entry at all
        let r = table(&b, &[], Some("MOT-SPI-BUS"), "", H7).unwrap();
        assert!(entries(&r).iter().all(Option::is_none));
        let r = table(&octopus_h723(), &[], Some("SPI1-BUS"), "MOTOR3=tmc5160", H7).unwrap();
        assert_eq!(entries(&r)[3], Some((T5160, 0, Route::Spi)));
    }

    /// `comm-pin-idle` (slice 2b): the states rendered into
    /// `idle_comm_pins!` for the Manta (`untouched` pins not taken, the
    /// default `pull-up` as before) and every refusal of section 2.4.
    #[test]
    fn comm_pin_idle_states_and_refusals() {
        use kiseki_board::model::ResourceKind;
        let manta = board_file("btt-manta-m8p-v2.0");
        // The same board with no pull-up on the comm lines (the Manta's
        // 470 ohm ones make `low` and `pull-down` refused).
        let mut b = manta.clone();
        for r in &mut b.resources {
            if let ResourceKind::Stepper(s) = &mut r.kind
                && let Some(d) = &mut s.driver
            {
                d.comm_pull_up_ohm = None;
            }
        }
        let idle = |b: &Board, r: &mut Resources, spi: Option<&str>, v: &str| {
            let e = kiseki_board::build_options::parse_comm_pin_idle(v)?;
            comm_pin_idle(b, r, &e, spi)
        };
        // M1 PC13 (module), M2 PE3, M3 PB9, M4 PB5, M5 PG14, M6 PG10, M7 PD5, M8 PC6.
        let mut r = table(&b, &[], None, "M1=tmc2209", H7).unwrap();
        let w = idle(
            &b,
            &mut r,
            None,
            "M2=low,M3=float,M4=untouched,M5=pull-down,M6=high,M7=pull-up",
        )
        .unwrap();
        assert!(w.is_empty(), "{w:?}");
        let s = driver_table_render(&r);
        assert!(s.contains("; 6] = [crate::drivers::idle_low($p.PE3), crate::drivers::idle_float($p.PB9), crate::drivers::idle_pull_down($p.PG14), crate::drivers::idle_high($p.PG10), crate::drivers::idle($p.PD5), crate::drivers::idle($p.PC6)]; pins"), "{s}");
        // No entry: every module-less pin pulled up, as before the option.
        let mut r = table(&b, &[], None, "M1=tmc2209", H7).unwrap();
        idle(&b, &mut r, None, "").unwrap();
        assert!(driver_table_render(&r).contains("; 7] = [crate::drivers::idle($p.PE3)"));
        // An unused motor's pin takes its state too.
        let mut r = table(&b, &["M8"], None, "", H7).unwrap();
        idle(&b, &mut r, None, "M8=low").unwrap();
        assert!(driver_table_render(&r).contains("crate::drivers::idle_low($p.PC6)]; pins"));

        let err = |b: &Board, modules: &str, spi: Option<&str>, v: &str| {
            let mut r = table(b, &[], spi, modules, H7).unwrap();
            idle(b, &mut r, spi, v).unwrap_err()
        };
        assert!(err(&b, "", None, "M9=low").contains("no stepper `M9`"));
        assert!(err(&b, "M1=tmc2209", None, "M1=low").contains("has a module"));
        assert!(err(&b, "", None, "M3=low,M2=low").contains("board motor order"));
        assert!(err(&b, "", None, "M2=low,M2=high").contains("listed twice"));
        // The Manta's own 470 ohm pull-ups: `low` and `pull-down` refused,
        // the others accepted.
        for v in ["M3=low", "M3=pull-down"] {
            assert!(err(&manta, "", None, v).contains("470 ohm pull-up"), "{v}");
        }
        let mut r = table(&manta, &[], None, "", H7).unwrap();
        idle(
            &manta,
            &mut r,
            None,
            "M2=high,M3=float,M4=untouched,M5=pull-up",
        )
        .unwrap();
        // `low` and `pull-down` on the bus the image opens: a fitted SPI
        // module would be selected; float and untouched warn. The bus is
        // named by the board bus or by the same wires declared by pins
        // (bit-banged): both open it.
        for spi in ["MOT-SPI-BUS", "@PG8,@PG7,@PG6"] {
            for v in ["M3=low", "M3=pull-down"] {
                assert!(
                    err(&b, "", Some(spi), v).contains("chip select asserted"),
                    "{spi} {v}"
                );
            }
            let mut r = table(&b, &[], Some(spi), "", H7).unwrap();
            let w = idle(
                &b,
                &mut r,
                Some(spi),
                "M2=float,M3=untouched,M4=high,M5=pull-up",
            )
            .unwrap();
            assert_eq!(w.len(), 2, "{spi}: {w:?}");
            assert!(
                w[0].contains("M2=float") && w[0].contains("no pull"),
                "{w:?}"
            );
        }
        // Another bus (SPI3) is not the sockets': `low` is fine there.
        let mut r = table(&b, &[], None, "", H7).unwrap();
        idle(&b, &mut r, Some("SPI3-BUS"), "M3=low").unwrap();
        // A soldered driver is no socket.
        let skr = board_file("btt-skr-mini-e3-v3.0");
        let d = skr.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        let e = kiseki_board::build_options::parse_comm_pin_idle("X=low").unwrap();
        let e = comm_pin_idle(&skr, &mut r, &e, None).unwrap_err();
        assert!(e.contains("soldered driver"), "{e}");
    }

    /// The Sovol Zero main board: two soldered TMC5160s on the declared
    /// SPI bus and a soldered TMC2209 on its own line; without the bus the
    /// SPI drivers are parked and have no entry.
    #[test]
    fn driver_table_sovol_main() {
        let b = board_file("sovol-zero-main");
        let r = table(&b, &[], Some("DRV-SPI-BUS"), "", H7).unwrap();
        assert_eq!(
            entries(&r),
            vec![
                Some((T5160, 0, Route::Spi)),
                Some((T5160, 0, Route::Spi)),
                Some((T2209, 3, Route::Line)),
            ]
        );
        let r = table(&b, &[], None, "", H7).unwrap();
        assert_eq!(entries(&r), vec![None, None, Some((T2209, 3, Route::Line))]);
    }

    /// The Sovol SV08 main board (STM32F103VE, high density): its six
    /// soldered TMC2209s each on its own line, address 3, accepted on the
    /// high-density F103 (TIM6/TIM7 and DMA2); the same lines on the
    /// F103CB keep the one-line rule (PA12 only), and the high-density
    /// rule refuses PA13/PA14 and ports past E.
    #[test]
    fn driver_table_sv08_main_lines_on_the_f103_high_density() {
        let b = board_file("sovol-sv08-main");
        assert_eq!(b.mcu.chip, "STM32F103VE");
        let r = table(&b, &[], None, "", F1).unwrap();
        assert_eq!(entries(&r), vec![Some((T2209, 3, Route::Line)); 6]);
        let pins: Vec<_> = r.motors.iter().map(|m| m.comm_pin.as_deref()).collect();
        assert_eq!(
            pins,
            [
                Some("PE1"),
                Some("PB7"),
                Some("PD2"),
                Some("PD6"),
                Some("PE6"),
                Some("PD10")
            ]
        );
        assert!(socket_lines(&r, "STM32F103VE").is_ok());
        // The RE's 64-pin package has no port E: its lines on PE1/PE6 are
        // refused with a message, not left to a compile error.
        let re = socket_lines(&r, "STM32F103RE").unwrap_err();
        assert!(
            re.contains("X (PE1)") && re.contains("64-pin") && re.contains("PD0 to PD2"),
            "{re}"
        );
        let mut on_d = r.clone();
        for m in &mut on_d.motors {
            m.comm_pin = Some("PD2".into());
        }
        assert!(socket_lines(&on_d, "STM32F103RE").is_ok());
        // The F103CB: one line on PA12 only, so six are refused; with
        // six motors the message suggests `unused-motors` all the same.
        let cb = socket_lines(&r, "STM32F103CB").unwrap_err();
        assert!(
            cb.contains("X (PE1)")
                && cb.contains("one, on PA12")
                && !cb.contains("does not help")
                && !cb.contains("stack frame")
                && cb.contains("unused-motors"),
            "{cb}"
        );
        for (pin, ok) in [
            ("PA13", false),
            ("PA14", false),
            ("PF3", false),
            ("PE16", false),
            ("PA12", true),
            ("PA15", true),
            ("PE15", true),
            ("PC0", true),
        ] {
            let mut r2 = r.clone();
            r2.motors[0].comm_pin = Some(pin.into());
            let got = socket_lines(&r2, "STM32F103VE");
            assert_eq!(got.is_ok(), ok, "{pin}: {got:?}");
            if let Err(e) = got {
                assert!(e.contains(pin) && e.contains("ports A to E"), "{e}");
            }
        }
        // An unused motor's line does not count.
        let mut r3 = r.clone();
        r3.motors[0].comm_pin = Some("PA13".into());
        park_motors(&mut r3, &["X"]).unwrap();
        assert!(socket_lines(&r3, "STM32F103VE").is_ok());
    }

    /// The Sovol SV06 ACE main board (GD32F425, the STM32F4 family): its
    /// four soldered TMC2209s each on its own line, address 0, every pin
    /// accepted by the F4's lines (any pin, as on the H7); the lines
    /// rendered idle in board motor order.
    #[test]
    fn driver_table_sv06_main_lines_on_the_f4() {
        let b = board_file("sovol-sv06-ace-main");
        let r = table(&b, &[], None, "", F4).unwrap();
        assert_eq!(entries(&r), vec![Some((T2209, 0, Route::Line)); 4]);
        assert!(socket_lines(&r, "STM32F446RE").is_ok());
        let pins: Vec<_> = r.motors.iter().map(|m| m.comm_pin.as_deref()).collect();
        assert_eq!(pins, [Some("PB7"), Some("PB5"), Some("PC11"), Some("PB13")]);
        // A line on port I (176-pin parts only) is refused on the F4, whose
        // firmware reaches ports A to H; the H7 keeps it.
        let mut r_i = r.clone();
        r_i.motors[2].comm_pin = Some("PI3".into());
        let e = socket_lines(&r_i, "STM32F446RE").unwrap_err();
        assert!(e.contains("PI3") && e.contains("ports A to H"), "{e}");
        assert!(socket_lines(&r_i, "STM32H723ZG").is_ok());
        r_i.motors[2].comm_pin = Some("PH3".into());
        assert!(socket_lines(&r_i, "STM32F446RE").is_ok());
        let s = driver_table_render(&r);
        assert!(
            s.contains("macro_rules! driver_lines { ($p:ident) => { [Some(crate::drivers::line_driven($p.PB7, (1, 7))), Some(crate::drivers::line_driven($p.PB5, (1, 5))), Some(crate::drivers::line_driven($p.PC11, (2, 11))), Some(crate::drivers::line_driven($p.PB13, (1, 13)))] }; }"),
            "{s}"
        );
        assert!(r.motors.iter().all(|m| m.line_driven));
        // A line driven at rest is the F4's only: the H7 and the F103
        // refuse it.
        for fam in [H7, F1] {
            let e = table(&b, &[], None, "", fam).unwrap_err();
            assert!(e.contains("built for the STM32F4 only"), "{e}");
        }
        // Without the fact the lines render as pull-up lines.
        let mut r_up = r.clone();
        for m in &mut r_up.motors {
            m.line_driven = false;
        }
        assert!(driver_table_render(&r_up).contains("Some(crate::drivers::line($p.PB7, (1, 7)))"));
        // The G0 still refuses a line.
        let e = table(&b, &[], None, "", G0).unwrap_err();
        assert!(e.contains("STM32G0's DMA cannot reach"), "{e}");
    }

    /// The pins of slice 2's driver task, rendered from the table: per
    /// entry its line or chip select, the comm pins without an entry (an
    /// unused motor's included) idle with pull-up, the routes, the SPI bus
    /// opened for the drivers only with an SPI entry.
    #[test]
    fn driver_table_pins() {
        let b = board_file("btt-manta-m8p-v2.0");
        let r = table(
            &b,
            &["M8"],
            Some("MOT-SPI-BUS"),
            "M1=tmc2209,M2=tmc5160,M5=tmc2209@1",
            H7,
        )
        .unwrap();
        let s = driver_table_render(&r);
        // M1 PC13, M2 PE3, M3 PB9, M4 PB5, M5 PG14, M6 PG10, M7 PD5, M8 PC6.
        assert!(s.contains("macro_rules! driver_lines { ($p:ident) => { [Some(crate::drivers::line($p.PC13, (2, 13))), None, None, None, Some(crate::drivers::line($p.PG14, (6, 14))), None, None, None] }; }"), "{s}");
        assert!(s.contains("macro_rules! driver_cs { ($p:ident) => { [None, Some(crate::drivers::cs($p.PE3)), None, None, None, None, None, None] }; }"), "{s}");
        assert!(s.contains("let pins: [embassy_stm32::gpio::Flex<'static>; 5] = [crate::drivers::idle($p.PB9), crate::drivers::idle($p.PB5), crate::drivers::idle($p.PG10), crate::drivers::idle($p.PD5), crate::drivers::idle($p.PC6)]; pins"), "{s}");
        assert!(
            s.contains("let cs: [embassy_stm32::gpio::Output<'static>; 0] = []; cs"),
            "{s}"
        );
        assert!(!s.contains("DRIVER_ATTACH"), "{s}");
        assert!(s.contains("pub const DRIVER_PINS: [&str; MOTOR_COUNT] = [\"PC13\", \"PE3\", \"-\", \"-\", \"PG14\", \"-\", \"-\", \"-\"];"), "{s}");
        assert!(
            driver_spi_render(&r).contains("crate::driver_spi::Bus::gpio($p.PG8, $p.PG7, $p.PG6)")
        );
        // The bus selected, no SPI module: the drivers do not open it (the
        // declared bus is then `spi_bus_open`'s), every comm pin idles.
        let mut r = table(&b, &[], Some("MOT-SPI-BUS"), "M1=tmc2209", H7).unwrap();
        assert_eq!(driver_spi_render(&r), "");
        let s = driver_table_render(&r);
        assert!(
            !s.contains("driver_cs") && s.contains("; 7] = [crate::drivers::idle($p.PE3)"),
            "{s}"
        );
        let open = spi_bus_open(&b, &mut r, Some("MOT-SPI-BUS"), false, H7).unwrap();
        assert_eq!(open.map(|o| o.name), Some("MOT-SPI-BUS".to_string()));
        // An SPI module: the bus is the drivers', not opened twice.
        let mut r = table(&b, &[], Some("MOT-SPI-BUS"), "M2=tmc5160", H7).unwrap();
        assert_eq!(
            spi_bus_open(&b, &mut r, Some("MOT-SPI-BUS"), false, H7).unwrap(),
            None
        );

        // The Sovol Zero main board: X/Y chip selects and Z's line.
        let b = board_file("sovol-zero-main");
        let r = table(&b, &[], Some("DRV-SPI-BUS"), "", H7).unwrap();
        let s = driver_table_render(&r);
        assert!(
            s.contains(
                "[Some(crate::drivers::cs($p.PE0)), Some(crate::drivers::cs($p.PD4)), None]"
            ),
            "{s}"
        );
        assert!(
            s.contains("[None, None, Some(crate::drivers::line($p.PA6, (0, 6)))]"),
            "{s}"
        );
        assert!(
            s.contains("Route::Spi, kiseki_fw_support::driver_route::Route::Spi, kiseki_fw_support::driver_route::Route::Line]"),
            "{s}"
        );
        assert!(s.contains("; 0] = []; pins"), "{s}");
        // X unused while the bus runs for Y: X's chip select parked high.
        let r = table(&b, &["X"], Some("DRV-SPI-BUS"), "", H7).unwrap();
        let s = driver_table_render(&r);
        assert!(s.contains("[crate::drivers::cs($p.PE0)]; cs"), "{s}");
        assert!(
            s.contains("[None, Some(crate::drivers::cs($p.PD4)), None]"),
            "{s}"
        );
        // Z unused: its line idles with pull-up, no line macro.
        let r = table(&b, &["Z"], Some("DRV-SPI-BUS"), "", H7).unwrap();
        let s = driver_table_render(&r);
        assert!(!s.contains("driver_lines"), "{s}");
        assert!(s.contains("[crate::drivers::idle($p.PA6)]; pins"), "{s}");

        // The SKR: UART entries only, no pin macros but the empty lists.
        let s = driver_table_render(&table(&skr(), &[], None, "", G0).unwrap());
        assert!(
            !s.contains("driver_lines") && !s.contains("driver_cs"),
            "{s}"
        );
    }

    /// A G0 board with the UART driver bus and a soldered TMC5160 (no repo
    /// board has it: the new mix of slice 2): both routes in one table.
    #[test]
    fn driver_table_g0_uart_and_soldered_spi() {
        let b = board_edited(
            "btt-skr-mini-e3-v3.0",
            "g0-mix",
            &[(
                "driver \"tmc2209\" {\n        uart-bus \"TMC-UART-BUS\" address=0",
                "driver \"tmc5160\" {\n        spi-bus \"SPI1-BUS\" cs=\"PC2\"",
            )],
        );
        let r = table(&b, &[], Some("SPI1-BUS"), "", G0).unwrap();
        assert_eq!(
            entries(&r),
            vec![
                Some((T5160, 0, Route::Spi)),
                Some((T2209, 2, Route::Uart)),
                Some((T2209, 1, Route::Uart)),
                Some((T2209, 3, Route::Uart)),
            ]
        );
        let s = driver_table_render(&r);
        assert!(s.contains("[kiseki_fw_support::driver_route::Route::Spi, kiseki_fw_support::driver_route::Route::Uart,"), "{s}");
    }

    /// The SV06 ACE toolhead (STM32F103CB): its extruder's TMC2209 on the
    /// USART3 single wire (PB10), routed to the UART bus at address 3; the
    /// same bus on a remapped or non-USART pin is refused.
    #[test]
    fn f103_single_wire_driver_bus() {
        let b = board_file("sovol-sv06-ace-toolhead");
        let r = table(&b, &[], None, "", F1).unwrap();
        assert_eq!(entries(&r), vec![Some((T2209, 3, Route::Uart))]);
        let bus = r.driver_bus.as_ref().unwrap();
        assert_eq!(bus.periph, "USART3");
        assert_eq!(bus.wiring, BusWiring::HalfDuplexTx("PB10".into()));
        // Its line is driven between datagrams (board `idle "driven"`);
        // the STM32G0 refuses that.
        assert!(bus.driven);
        let rendered = render(&r);
        assert!(
            rendered
                .contains("\"TMC-E-UART-BUS on USART3 half duplex on PB10 (TX), driven at idle\""),
            "{rendered}"
        );
        let e = table(&b, &[], None, "", G0).unwrap_err();
        assert!(e.contains("built for the STM32F103 only"), "{e}");
        let plain = board_edited(
            "sovol-sv06-ace-toolhead",
            "sv06-th-bus-pull-up",
            &[("    idle \"driven\"\n", "")],
        );
        let r_up = table(&plain, &[], None, "", F1).unwrap();
        assert!(!r_up.driver_bus.as_ref().unwrap().driven);
        let s = render(&r);
        assert!(
            s.contains("macro_rules! driver_uart { ($p:ident) => { ($p.USART3, $p.PB10) }; }"),
            "{s}"
        );
        // USART3's partial remap TX (PC10): not built.
        let remapped = board_edited(
            "sovol-sv06-ace-toolhead",
            "pc10",
            &[(
                "peripheral=\"USART3\" tx=\"PB10\"",
                "peripheral=\"USART3\" tx=\"PC10\"",
            )],
        );
        let e = table(&remapped, &[], None, "", F1).unwrap_err();
        assert!(e.contains("USART3 (PB10) only"), "{e}");
        assert_eq!(stm32f103_usart_tx("USART3", "PB10"), Some("USART3"));
        assert_eq!(stm32f103_usart_tx("USART1", "PA9"), Some("USART1"));
        assert_eq!(stm32f103_usart_tx("USART2", "PA2"), Some("USART2"));
        assert_eq!(stm32f103_usart_tx("USART3", "PC10"), None);
        assert_eq!(stm32f103_usart_tx("UART4", "PC10"), None);
        assert_eq!(stm32f103_usart_tx("USART1", "PB6"), None);
    }

    /// Every refusal of the resolver.
    #[test]
    fn driver_table_refusals() {
        let manta = board_file("btt-manta-m8p-v2.0");
        let err = |b: &Board, unused: &[&str], spi: Option<&str>, m: &str, f| {
            table(b, unused, spi, m, f).unwrap_err()
        };
        for (e, want) in [
            (err(&manta, &[], None, "M9=tmc2209", H7), "no stepper `M9`"),
            (
                err(&skr(), &[], None, "X=tmc2209", G0),
                "stepper `X` has a soldered driver",
            ),
            (
                err(&manta, &["M2"], None, "M2=tmc2209", H7),
                "left unused by this image",
            ),
            (
                err(&manta, &[], None, "M2=tmc5160", H7),
                "on spi-bus `MOT-SPI-BUS`, which this image does not open",
            ),
            (
                err(&manta, &[], None, "M3=tmc2209,M1=tmc2209", H7),
                "board motor order",
            ),
            (
                err(&manta, &[], None, "M1=tmc2209", G0),
                "STM32H7, the STM32F4 and the STM32F103 only",
            ),
            // M1's line is PC13: not TIM1_ETR.
            (
                err(&manta, &[], None, "M1=tmc2209", F1),
                "on PA12 only (TIM1_ETR",
            ),
            (
                err(&skr(), &[], None, "", H7),
                "STM32G0 and the STM32F103 only",
            ),
            // The SKR's bus is TX and RX through resistors: not the F103's
            // single wire.
            (
                err(&skr(), &[], None, "", F1),
                "single wire (`mode \"single-wire\"`) on the TX pin of USART1 (PA9)",
            ),
            (
                err(&octopus_h723(), &[], Some("SPI1-BUS"), "MOTOR0=tmc5160", F1),
                "not built for the STM32F103",
            ),
        ] {
            assert!(e.contains(want), "{want}: {e}");
        }
        // a module in the plain (no SPI bus) socket shape
        let no_spi = board_edited(
            "btt-manta-m8p-v2.0",
            "no-spi",
            &[(
                "        spi-bus \"MOT-SPI-BUS\"                // SPI modules: comm-pin is their CS\n        diag \"PF4\"",
                "        diag \"PF4\"",
            )],
        );
        assert!(
            err(&no_spi, &[], Some("MOT-SPI-BUS"), "M1=tmc5160", H7).contains("names no SPI bus"),
        );
        // a socket without a line
        let no_line = board_edited(
            "btt-manta-m8p-v2.0",
            "no-line",
            &[(
                "        comm-pin \"PC13\" pull-up-ohm=470                      // net M1-CS\n        spi-bus \"MOT-SPI-BUS\"                // SPI modules: comm-pin is their CS\n",
                "",
            )],
        );
        assert!(err(&no_line, &[], None, "M1=tmc2209", H7).contains("has no line"));
        // a TMC2209 address above 3 (the option parser refuses it first)
        let d = manta.resolve(&DeviceChoices::default()).unwrap();
        let mut r = resources(&d, &[], None).unwrap();
        let m = [kiseki_board::build_options::SocketModule {
            motor: "M1".into(),
            kind: kiseki_board::build_options::SocketModuleKind::Tmc2209,
            address: 4,
        }];
        assert!(
            driver_table(&manta, &mut r, &m, H7)
                .unwrap_err()
                .contains("above 3")
        );
    }
}
