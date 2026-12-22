// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The board editor's chip facts: `setup.chips`, `setup.chip_pins` and the
//! board summary of `setup.validate`. Read only, from `kiseki-board`'s
//! tables: the build table (`build_target`), the timer-channel tables
//! (`timers`) and the RP2040's pin rules. Nothing is added to them here:
//! what they do not know is listed as unknown.

use kiseki_api::setup_board::{
    BaseSummary, BoardSummary, ChipInfo, ChipPin, ChipPins, ChipsResult, FirmwareTimer,
    LinkSummary, MAX_CHIP, PinFunction, PinUse,
};
use kiseki_api::{ApiError, ErrorCode};
use kiseki_board::Board;
use kiseki_board::build_target::{
    BUILD_TARGETS, BuildTarget, ChipFamily, ProfileRule, build_target, can_bridge_refusal,
    usb_can_refusal,
};
use kiseki_board::model::{Bootloader, LinkKind};
use kiseki_board::timers;

/// The RP2040's pins: `GPIO0`..`GPIO29` and the dedicated USB pins
/// (`kiseki_board::model::Pin::fits`).
const RP2040_GPIOS: u8 = 30;

fn profile_words(rule: ProfileRule) -> &'static str {
    match rule {
        ProfileRule::Release => "release",
        ProfileRule::SmallAtMost128Kib => "release-small at 128 KiB of flash or less, else release",
        ProfileRule::Small => "release-small",
    }
}

fn info(t: &BuildTarget) -> ChipInfo {
    ChipInfo {
        chip: t.chip.to_string(),
        family: t.family.name().to_string(),
        crate_name: t.crate_name().to_string(),
        rust_target: t.target().to_string(),
        feature: t.feature.to_string(),
        build_feature: t.build_feature().to_string(),
        profile: profile_words(t.profile).to_string(),
        can_bridge: can_bridge_refusal(t.chip),
        usb_and_can: usb_can_refusal(t.chip, true, true),
        pins_exact: t.family == ChipFamily::Rp2040,
    }
}

/// `setup.chips`.
pub fn chips() -> ChipsResult {
    ChipsResult {
        chips: BUILD_TARGETS.iter().map(info).collect(),
    }
}

/// `setup.chip_pins`.
pub fn chip_pins(chip: &str) -> Result<ChipPins, ApiError> {
    if chip.is_empty() || chip.len() > MAX_CHIP || !chip.chars().all(|c| c.is_ascii_graphic()) {
        return Err(ApiError::new(
            ErrorCode::BadRequest,
            format!(
                "setup.chip_pins: a chip name is 1 to {MAX_CHIP} printable ASCII characters, \
                 like \"STM32G0B1RE\""
            ),
        ));
    }
    let row = build_target(chip);
    let family = row.map(|t| t.family).or_else(|| ChipFamily::of_chip(chip));
    let mut pins = Vec::new();
    let mut sources = Vec::new();
    let mut unknown = Vec::new();
    let notation;
    let exact;
    match family {
        Some(ChipFamily::Rp2040) => {
            notation = "GPIO0 to GPIO29, and the dedicated USB pins USB_DP and USB_DM".to_string();
            exact = true;
            for n in 0..RP2040_GPIOS {
                let name = format!("GPIO{n}");
                let functions = timers::rp2040_slice(&name)
                    .map(|(s, c)| PinFunction {
                        kind: "pwm-slice".into(),
                        name: format!("PWM{s}_{}", if c == 1 { 'A' } else { 'B' }),
                        af: None,
                        pwm_refused: None,
                        led_refused: None,
                        reserved_when: None,
                    })
                    .into_iter()
                    .collect();
                pins.push(ChipPin { name, functions });
            }
            for (name, what) in [("USB_DP", "USB D+"), ("USB_DM", "USB D-")] {
                pins.push(ChipPin {
                    name: name.into(),
                    functions: vec![PinFunction {
                        kind: "usb".into(),
                        name: what.into(),
                        af: None,
                        pwm_refused: None,
                        led_refused: None,
                        reserved_when: None,
                    }],
                });
            }
            sources.push(
                "RP2040 datasheet 2.19.2, Table 280: PWM slice (n / 2) mod 8, channel A for an \
                 even n"
                    .into(),
            );
            unknown.extend([
                "ADC inputs".to_string(),
                "UART, SPI and I2C pins".to_string(),
            ]);
        }
        Some(_) => {
            notation = "P<port><n>, port A to K and n 0 to 15: the names Kiseki accepts for an \
                        STM32; which of them this chip has is not in Kiseki's tables"
                .to_string();
            exact = false;
            match timers::table(chip) {
                Some((t, src)) => {
                    for (name, chans) in t {
                        pins.push(ChipPin {
                            name: (*name).to_string(),
                            functions: chans
                                .iter()
                                .map(|c| PinFunction {
                                    kind: if c.n { "timer-n" } else { "timer" }.into(),
                                    name: c.name(),
                                    af: Some(c.af),
                                    pwm_refused: timers::pwm_refusal(chip, c),
                                    led_refused: timers::led_refusal(chip, c),
                                    reserved_when: timers::reserved_when(chip, c.timer),
                                })
                                .collect(),
                        });
                    }
                    sources.push(format!(
                        "timer channels: {src} (crates/kiseki-board/src/timers.rs; only the \
                         pins a board needed are listed)"
                    ));
                    sources.push(
                        "which timers the firmware drives: crates/kiseki-board/src/timers.rs \
                         (the rules the firmware build applies)"
                            .into(),
                    );
                    if row.is_none() {
                        unknown.push(format!(
                            "whether this chip has the listed pins: the table is the {} die's, \
                             and no firmware is built for this package",
                            chip.get(..9).unwrap_or(chip).to_ascii_uppercase()
                        ));
                    }
                    unknown.push("timer channels of the pins not listed".to_string());
                }
                None => unknown.push("timer channels (no hardware PWM table)".to_string()),
            }
            unknown.extend([
                "the chip's pin list".to_string(),
                "ADC inputs".to_string(),
                "UART, SPI, I2C, CAN and USB pins".to_string(),
                "debug (SWD) pins".to_string(),
            ]);
        }
        None => {
            notation = "unknown: no firmware is built for this chip".to_string();
            exact = false;
            unknown.push("every pin fact: Kiseki has no tables for this chip".to_string());
        }
    }
    let mut firmware_timers: Vec<FirmwareTimer> = family
        .map(timers::reserved)
        .unwrap_or(&[])
        .iter()
        .map(|(t, what)| FirmwareTimer {
            timer: *t,
            what: (*what).to_string(),
            when: None,
        })
        .collect();
    if family == Some(ChipFamily::H7) {
        firmware_timers.extend(
            timers::PRECISE_DMA_TIMERS
                .iter()
                .map(|(t, what)| FirmwareTimer {
                    timer: *t,
                    what: (*what).to_string(),
                    when: Some("step-output \"precise-dma\"".into()),
                }),
        );
    }
    Ok(ChipPins {
        firmware_timers,
        chip: chip.to_string(),
        known: row.is_some(),
        info: row.map(info),
        pins_exact: exact && row.is_some(),
        notation,
        pins,
        sources,
        unknown,
    })
}

/// The board part of `setup.validate`'s summary.
pub fn board_summary(b: &Board) -> BoardSummary {
    let row = build_target(&b.mcu.chip);
    let (bootloader, app_offset) = match &b.mcu.bootloader {
        Bootloader::None => ("none".to_string(), 0),
        Bootloader::Kind { kind, offset } => (kind.clone(), *offset),
    };
    BoardSummary {
        id: b.id.clone(),
        name: b.info.name.clone(),
        chip: b.mcu.chip.clone(),
        target: row.map(info),
        profile: row.map(|t| t.profile.profile(b.mcu.flash_kib).to_string()),
        flash_kib: b.mcu.flash_kib,
        bootloader,
        app_offset,
        links: b
            .links
            .iter()
            .map(|l| LinkSummary {
                name: l.name.clone(),
                kind: match l.kind {
                    LinkKind::Usb { .. } => "usb",
                    LinkKind::Can { .. } => "can",
                    LinkKind::Uart(_) => "uart",
                    LinkKind::Process => "process",
                }
                .to_string(),
            })
            .collect(),
        hash: format!("{:016x}", b.hash()),
        pins: b
            .pin_map()
            .into_iter()
            .map(|p| PinUse {
                pin: p.pin.as_str().to_string(),
                users: p.users,
                aliases: p.aliases,
            })
            .collect(),
        bases: b
            .bases
            .iter()
            .map(|x| BaseSummary {
                id: x.id.clone(),
                path: x.file.display().to_string(),
                beside: x.beside(),
                shadows: x.shadowed.iter().map(|p| p.display().to_string()).collect(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_build_chip_answers() {
        for t in BUILD_TARGETS {
            let p = chip_pins(t.chip).unwrap();
            assert!(p.known, "{}", t.chip);
            assert_eq!(p.info.as_ref().unwrap().chip, t.chip);
            assert!(!p.unknown.is_empty() || p.pins_exact, "{}", t.chip);
            // Every listed pin is a well-formed pin of the family.
            for pin in &p.pins {
                let parsed = kiseki_board::model::Pin::parse(&pin.name).unwrap();
                assert!(parsed.fits(t.family), "{} {}", t.chip, pin.name);
            }
        }
    }

    #[test]
    fn timer_tables_are_passed_through() {
        let p = chip_pins("stm32g0b1re").unwrap();
        assert!(p.known && !p.pins_exact);
        let pb8 = p.pins.iter().find(|x| x.name == "PB8").unwrap();
        let names: Vec<&str> = pb8.functions.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["TIM16_CH1", "TIM4_CH3"]);
        assert_eq!(pb8.functions[1].af, Some(9));
        let pd3 = p.pins.iter().find(|x| x.name == "PD3").unwrap();
        assert_eq!(pd3.functions[0].kind, "timer-n");
        // A chip without a table lists no pins and says so.
        let f1 = chip_pins("STM32F103CB").unwrap();
        assert!(f1.pins.is_empty());
        assert!(f1.unknown.iter().any(|u| u.starts_with("timer channels")));
        assert!(f1.unknown.iter().any(|u| u.contains("ADC")));
    }

    /// Should-fix 1 of the S4 review: the G0B1 table's TIM2, TIM4 and
    /// TIM16 channels are said to be the firmware's, never offered as
    /// driven; the answer is `kiseki_board::timers`' rules (which a test in
    /// `kiseki-fw-support` pins to the firmware build's own checks).
    #[test]
    fn channels_the_firmware_keeps_are_marked() {
        let p = chip_pins("STM32G0B1RE").unwrap();
        let f = |pin: &str, name: &str| {
            p.pins
                .iter()
                .find(|x| x.name == pin)
                .and_then(|x| x.functions.iter().find(|f| f.name == name))
                .cloned()
                .unwrap()
        };
        for (pin, name, why) in [
            ("PA0", "TIM2_CH1", "device tick"),
            ("PA1", "TIM2_CH2", "device tick"),
            ("PC6", "TIM2_CH3", "device tick"),
            ("PC7", "TIM2_CH4", "device tick"),
            ("PB8", "TIM16_CH1", "entropy"),
            ("PB8", "TIM4_CH3", "time driver"),
            ("PB9", "TIM4_CH4", "time driver"),
        ] {
            let x = f(pin, name);
            assert!(
                x.pwm_refused.as_deref().unwrap().contains(why),
                "{pin} {name}"
            );
            assert!(
                x.led_refused.as_deref().unwrap().contains(why),
                "{pin} {name}"
            );
        }
        for (pin, name) in [
            ("PC6", "TIM3_CH1"),
            ("PB5", "TIM3_CH2"),
            ("PB15", "TIM15_CH2"),
        ] {
            assert_eq!(f(pin, name).pwm_refused, None, "{pin} {name}");
        }
        let pb9 = f("PB9", "TIM17_CH1");
        assert_eq!((pb9.pwm_refused, pb9.led_refused), (None, None));
        assert!(
            f("PD3", "TIM1_CH2N")
                .pwm_refused
                .unwrap()
                .contains("complementary")
        );
        assert_eq!(f("PD3", "TIM1_CH2N").led_refused, None);
        let t: Vec<(u8, bool)> = p
            .firmware_timers
            .iter()
            .map(|t| (t.timer, t.when.is_some()))
            .collect();
        assert_eq!(t, [(2, false), (4, false), (16, false)]);
        // H723: TIM4 drives PWM; no LED driver; precise-dma's TIM5/TIM8.
        let h = chip_pins("STM32H723ZE").unwrap();
        let pd12 = &h.pins.iter().find(|x| x.name == "PD12").unwrap().functions[0];
        assert_eq!(pd12.pwm_refused, None);
        assert!(pd12.led_refused.is_some());
        let pa8 = &h.pins.iter().find(|x| x.name == "PA8").unwrap().functions[0];
        assert_eq!(pa8.reserved_when, None);
        assert!(
            h.firmware_timers
                .iter()
                .any(|t| t.timer == 8 && t.when.as_deref() == Some("step-output \"precise-dma\""))
        );
        // Every chip: the answer is the board crate's rules.
        for t in BUILD_TARGETS {
            for pin in chip_pins(t.chip).unwrap().pins {
                for f in pin.functions.iter().filter(|f| f.kind.starts_with("timer")) {
                    let (tm, c) = timers::parse_channel(f.name.trim_end_matches('N')).unwrap();
                    let tc = timers::TimerChannel {
                        timer: tm,
                        channel: c,
                        af: f.af.unwrap(),
                        n: f.kind == "timer-n",
                    };
                    assert_eq!(f.pwm_refused, timers::pwm_refusal(t.chip, &tc));
                    assert_eq!(f.led_refused, timers::led_refusal(t.chip, &tc));
                }
            }
        }
    }

    /// Minor 5 of the S4 review: the notation is what Kiseki accepts, and
    /// a family member without a build row is told the table is its die's.
    #[test]
    fn notation_and_unbuilt_packages_say_what_is_known() {
        let p = chip_pins("STM32G0B1RE").unwrap();
        assert!(
            p.notation.contains("the names Kiseki accepts"),
            "{}",
            p.notation
        );
        assert!(!p.unknown.iter().any(|u| u.contains("listed pins")));
        let k = chip_pins("stm32g0b1kb").unwrap();
        assert!(!k.known);
        assert!(
            k.unknown
                .iter()
                .any(|u| u.contains("listed pins") && u.contains("STM32G0B1 die")),
            "{:?}",
            k.unknown
        );
    }

    #[test]
    fn rp2040_pins_are_exact() {
        let p = chip_pins("RP2040").unwrap();
        assert!(p.pins_exact);
        assert_eq!(p.pins.len(), 32);
        let g13 = p.pins.iter().find(|x| x.name == "GPIO13").unwrap();
        assert_eq!(g13.functions[0].name, "PWM6_B");
    }

    #[test]
    fn unknown_and_bad_chips() {
        let p = chip_pins("ATSAMD51").unwrap();
        assert!(!p.known && p.info.is_none() && p.pins.is_empty());
        // A family member without its own build row: notation known, not built.
        let h = chip_pins("STM32H723VG").unwrap();
        assert!(!h.known && !h.pins.is_empty());
        for bad in ["", "STM32 G0", &"X".repeat(MAX_CHIP + 1), "PA\u{e9}"] {
            assert_eq!(chip_pins(bad).unwrap_err().code, ErrorCode::BadRequest);
        }
    }
}
