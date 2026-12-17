// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Timer output channels per chip, for hardware PWM (`pwm-output ... pwm=`)
//! and the addressable LED data line (`neopixel ... timer=`).
//!
//! A partial chip database: for each chip family Kiseki builds, the
//! timer channels (`TIMx_CHy`; a complementary `CHyN` output only where a
//! `neopixel` pin has nothing else, never for a `pwm-output`) of the pins listed, with their alternate-function number, transcribed
//! from the datasheets in the reference folder (see each table). A pin
//! that is not listed cannot be given `pwm=`; the error names this file.
//! Add pins from the same datasheet table when a board needs them.
//!
//! Whether the firmware can use a timer at all (TIM2 is the device tick,
//! TIM4 Embassy's time driver on the G0B1, ...) is firmware knowledge and checked by
//! the firmware build (`kiseki_fw_support::tables::hw_pwm`), not here.

/// One timer output channel of a pin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimerChannel {
    /// Timer number (`TIM15` -> 15).
    pub timer: u8,
    /// Channel 1..=4.
    pub channel: u8,
    /// GPIO alternate function selecting it on this pin.
    pub af: u8,
    /// The complementary output `TIMx_CHyN` (usable for a `neopixel`
    /// data line only).
    pub n: bool,
}

const fn ch(timer: u8, channel: u8, af: u8) -> TimerChannel {
    TimerChannel {
        timer,
        channel,
        af,
        n: false,
    }
}

const fn chn(timer: u8, channel: u8, af: u8) -> TimerChannel {
    TimerChannel {
        timer,
        channel,
        af,
        n: true,
    }
}

impl TimerChannel {
    /// `"TIM1_CH2N"`.
    pub fn name(&self) -> String {
        format!(
            "TIM{}_CH{}{}",
            self.timer,
            self.channel,
            if self.n { "N" } else { "" }
        )
    }
}

/// STM32G0B1, DS13560 Rev 6, section 4 "Pinouts, pin description and
/// alternate functions": Table 13 (port A, AF0..AF7, p. 56), Table 15
/// (port B, AF0..AF7, pp. 58-59), Table 16 (port B, AF8..AF15, p. 59),
/// Table 17 (port C, p. 60), Table 18 (port D, p. 61).
/// Pins and their timer channels.
pub type ChipTable = &'static [(&'static str, &'static [TimerChannel])];

const G0B1: ChipTable = &[
    // Table 13: PA0 AF2 TIM2_CH1_ETR; PA1 AF2 TIM2_CH2 (AF5 TIM15_CH1N,
    // complementary: not listed); PA8 AF2 TIM1_CH1.
    ("PA0", &[ch(2, 1, 2)]),
    ("PA1", &[ch(2, 2, 2)]),
    ("PA8", &[ch(1, 1, 2)]),
    // Table 15/16: PB5 AF1 TIM3_CH2; PB8 AF2 TIM16_CH1, AF9 TIM4_CH3;
    // PB9 AF2 TIM17_CH1, AF9 TIM4_CH4; PB15 AF5 TIM15_CH2 (AF2 TIM1_CH3N
    // and AF4 TIM15_CH1N complementary: not listed).
    ("PB5", &[ch(3, 2, 1)]),
    ("PB8", &[ch(16, 1, 2), ch(4, 3, 9)]),
    ("PB9", &[ch(17, 1, 2), ch(4, 4, 9)]),
    ("PB15", &[ch(15, 2, 5)]),
    // Table 17: PC6 AF1 TIM3_CH1, AF2 TIM2_CH3; PC7 AF1 TIM3_CH2, AF2
    // TIM2_CH4.
    ("PC6", &[ch(3, 1, 1), ch(2, 3, 2)]),
    ("PC7", &[ch(3, 2, 1), ch(2, 4, 2)]),
    // Table 18: PD3 AF2 TIM1_CH2N (its only timer function; AF0
    // USART2_CTS, AF1 SPI2_MISO/I2S2_MCK, AF3 USART5_TX).
    ("PD3", &[chn(1, 2, 2)]),
];

/// STM32H723, DS13313 Rev 5, Table 8 "STM32H723 pin alternate functions":
/// PA8 p. 73, PD12..PD15 p. 79, PE5 p. 80.
const H723: ChipTable = &[
    // PA8 AF1 TIM1_CH1.
    ("PA8", &[ch(1, 1, 1)]),
    // PD12..PD15 AF2 TIM4_CH1..CH4.
    ("PD12", &[ch(4, 1, 2)]),
    ("PD13", &[ch(4, 2, 2)]),
    ("PD14", &[ch(4, 3, 2)]),
    ("PD15", &[ch(4, 4, 2)]),
    // PE5 AF4 TIM15_CH1.
    ("PE5", &[ch(15, 1, 4)]),
];

/// The table of a chip (`mcu` name, e.g. `"STM32G0B1RC"`), `None` for a
/// chip without one, and its source for messages.
pub fn table(chip: &str) -> Option<(ChipTable, &'static str)> {
    let c = chip.to_ascii_uppercase();
    if c.starts_with("STM32G0B1") {
        Some((G0B1, "DS13560 Rev 6, Tables 13-17"))
    } else if c.starts_with("STM32H723") {
        Some((H723, "DS13313 Rev 5, Table 8"))
    } else {
        None
    }
}

/// The timer channels of `pin` on `chip` (empty: none listed).
pub fn channels(chip: &str, pin: &str) -> &'static [TimerChannel] {
    table(chip)
        .and_then(|(t, _)| t.iter().find(|(p, _)| *p == pin))
        .map_or(&[], |(_, c)| c)
}

/// `"TIM15_CH2"` -> (15, 2).
pub fn parse_channel(s: &str) -> Option<(u8, u8)> {
    let rest = s.strip_prefix("TIM")?;
    let (t, c) = rest.split_once("_CH")?;
    let timer: u8 = t.parse().ok()?;
    let channel: u8 = c.parse().ok()?;
    ((1..=24).contains(&timer) && (1..=4).contains(&channel)).then_some((timer, channel))
}

/// Check `pwm="TIMx_CHy"` on `pin`: the alternate function, or the error.
pub fn resolve(chip: &str, pin: &str, timer: u8, channel: u8) -> Result<u8, String> {
    if chip.eq_ignore_ascii_case("RP2040") {
        let hint = rp2040_slice(pin)
            .map(|(s, c)| format!(": `pwm=\"PWM{s}_{}\"`", if c == 1 { 'A' } else { 'B' }))
            .unwrap_or_default();
        return Err(format!(
            "the RP2040 has no timer channels; a pin's hardware PWM is its PWM slice channel{hint}"
        ));
    }
    let Some((t, src)) = table(chip) else {
        return Err(format!(
            "no timer-channel table for chip {chip} (crates/kiseki-board/src/timers.rs): hardware PWM is not available on it; leave `pwm=` out (software PWM)"
        ));
    };
    let list = t
        .iter()
        .find(|(p, _)| *p == pin)
        .map_or(&[][..], |(_, c)| *c);
    // A `pwm-output` never takes a complementary output.
    let list: Vec<TimerChannel> = list.iter().copied().filter(|c| !c.n).collect();
    if let Some(c) = list
        .iter()
        .find(|c| c.timer == timer && c.channel == channel)
    {
        return Ok(c.af);
    }
    if list.is_empty() {
        Err(format!(
            "pin {pin} has no timer channel in the {chip} table ({src}; crates/kiseki-board/src/timers.rs lists only checked pins)"
        ))
    } else {
        let names: Vec<String> = list
            .iter()
            .map(|c| format!("TIM{}_CH{}", c.timer, c.channel))
            .collect();
        Err(format!(
            "pin {pin} has no TIM{timer}_CH{channel}; its timer channels: {} ({src})",
            names.join(", ")
        ))
    }
}

/// `"PWM2_A"` -> (2, 1), `"PWM0_B"` -> (0, 2): an RP2040 PWM slice
/// (0..=7) and channel (1 = A, 2 = B).
pub fn parse_slice(s: &str) -> Option<(u8, u8)> {
    let (n, c) = s.strip_prefix("PWM")?.split_once('_')?;
    if n.len() != 1 {
        return None;
    }
    let slice: u8 = n.parse().ok().filter(|s| *s <= 7)?;
    let channel = match c {
        "A" => 1,
        "B" => 2,
        _ => return None,
    };
    Some((slice, channel))
}

/// The PWM slice and channel (1 = A, 2 = B) of RP2040 pin `GPIO<n>`: slice
/// (n / 2) mod 8, channel A for an even n (RP2040 datasheet 2.19.2, Table
/// 280, function F4; every GPIO has one). `None` for another name.
pub fn rp2040_slice(pin: &str) -> Option<(u8, u8)> {
    let n: u8 = pin
        .strip_prefix("GPIO")?
        .parse()
        .ok()
        .filter(|n| *n <= 29)?;
    Some(((n / 2) % 8, 1 + n % 2))
}

/// Check `pwm="PWM<s>_<A|B>"` on `pin` of `chip`: the slice channel of
/// the pin, or the error.
pub fn resolve_slice(chip: &str, pin: &str, slice: u8, channel: u8) -> Result<(), String> {
    let ch = |c: u8| if c == 1 { 'A' } else { 'B' };
    if !chip.eq_ignore_ascii_case("RP2040") {
        return Err(format!(
            "`PWM{slice}_{}` is an RP2040 PWM slice channel; {chip} has timer channels (`pwm=\"TIMx_CHy\"`)",
            ch(channel)
        ));
    }
    match rp2040_slice(pin) {
        Some((s, c)) if (s, c) == (slice, channel) => Ok(()),
        Some((s, c)) => Err(format!(
            "pin {pin} has no PWM{slice}_{}; its PWM channel is PWM{s}_{} (slice = (n / 2) mod 8, A for an \
             even n; RP2040 datasheet 2.19.2, Table 280)",
            ch(channel),
            ch(c)
        )),
        None => Err(format!("pin {pin} is not a GPIO with a PWM channel")),
    }
}

/// `"TIM1_CH1"` -> (1, 1, false), `"TIM1_CH2N"` -> (1, 2, true): a timer
/// output for a `neopixel` data line.
pub fn parse_output(s: &str) -> Option<(u8, u8, bool)> {
    match s.strip_suffix('N') {
        Some(base) => parse_channel(base).map(|(t, c)| (t, c, true)),
        None => parse_channel(s).map(|(t, c)| (t, c, false)),
    }
}

/// Check `timer="TIMx_CHy[N]"` on `pin` (a `neopixel` data line): the
/// alternate function, or the error.
pub fn resolve_output(
    chip: &str,
    pin: &str,
    timer: u8,
    channel: u8,
    n: bool,
) -> Result<u8, String> {
    let want = TimerChannel {
        timer,
        channel,
        af: 0,
        n,
    }
    .name();
    if chip.eq_ignore_ascii_case("RP2040") {
        return Err(
            "an RP2040 drives an addressable LED line from PIO, on any GPIO: leave `timer=` out"
                .to_string(),
        );
    }
    let Some((t, src)) = table(chip) else {
        return Err(format!(
            "no timer-channel table for chip {chip} (crates/kiseki-board/src/timers.rs): the firmware cannot drive addressable LEDs on it; leave `timer=` out"
        ));
    };
    let list = t
        .iter()
        .find(|(p, _)| *p == pin)
        .map_or(&[][..], |(_, c)| *c);
    if let Some(c) = list
        .iter()
        .find(|c| c.timer == timer && c.channel == channel && c.n == n)
    {
        return Ok(c.af);
    }
    if list.is_empty() {
        Err(format!(
            "pin {pin} has no timer channel in the {chip} table ({src}; crates/kiseki-board/src/timers.rs lists only checked pins)"
        ))
    } else {
        let names: Vec<String> = list.iter().map(TimerChannel::name).collect();
        Err(format!(
            "pin {pin} has no {want}; its timer channels: {} ({src})",
            names.join(", ")
        ))
    }
}
