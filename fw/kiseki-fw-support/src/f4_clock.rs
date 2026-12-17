// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The clock of the STM32F4's (and the GD32F425's) APB1 timers, TIM2 the
//! device tick among them, decoded from the RCC registers as they are
//! (no_std, host-testable). The boot check of `chip/f4.rs` compares it
//! with the clock the image was built for, so a setting left behind by a
//! bootloader (the timer-clock multiplier, a SYSCLK switch that did not
//! happen) cannot go unnoticed behind embassy's computed frequency.
//!
//! Register layouts: RM0090 Rev 23, section 6.3.2 RCC_PLLCFGR (p. 164),
//! 6.3.3 RCC_CFGR (p. 166) and 6.3.25 RCC_DCKCFGR (TIMPRE, bit 24,
//! p. 208); the GD32F425's RCU_PLL, RCU_CFG0 and RCU_CFG1 (TIMERSEL, bit
//! 24) have the same fields at the same places (GD32F4xx User Manual Rev
//! 2.8, sections 4.3.2, 4.3.3 and 4.3.25, pp. 102, 104 and 144). The timer rule is the same on both:
//! with the multiplier bit clear an APB timer runs at the APB clock when
//! its prescaler is 1 and at twice it otherwise; with it set, at HCLK when
//! the prescaler is 1, 2 or 4 and at four times the APB clock otherwise.

/// The HSI: 16 MHz on every part.
pub const HSI_HZ: u32 = 16_000_000;

/// The raw register words the decoding needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Regs {
    /// RCC_CFGR (RCU_CFG0).
    pub cfgr: u32,
    /// RCC_PLLCFGR (RCU_PLL).
    pub pllcfgr: u32,
    /// TIMPRE (RCC_DCKCFGR bit 24) or TIMERSEL (RCU_CFG1 bit 24); `false`
    /// on the STM32F407, which has neither.
    pub timer_x4: bool,
}

/// Bit 24 of RCC_DCKCFGR (TIMPRE) and RCU_CFG1 (TIMERSEL).
pub const TIMER_X4_BIT: u32 = 1 << 24;

/// SYSCLK from the RCC_CFGR switch status (SWS) and the PLL; `None` for a
/// source this image never selects (the F446's PLL R, SWS = 11) or a PLL
/// setting that is not a clock (M below 2, an HSE source without a
/// crystal).
pub fn sysclk_hz(r: &Regs, hse_hz: Option<u32>) -> Option<u32> {
    match (r.cfgr >> 2) & 0b11 {
        0b00 => Some(HSI_HZ),
        0b01 => hse_hz,
        0b10 => {
            let input = if r.pllcfgr & (1 << 22) != 0 {
                hse_hz?
            } else {
                HSI_HZ
            };
            let m = r.pllcfgr & 0x3F;
            let n = (r.pllcfgr >> 6) & 0x1FF;
            let p: u64 = match (r.pllcfgr >> 16) & 0b11 {
                0b00 => 2,
                0b01 => 4,
                0b10 => 6,
                _ => 8,
            };
            if m < 2 {
                return None;
            }
            let hz = u64::from(input)
                .checked_mul(u64::from(n))?
                .checked_div(u64::from(m))?
                .checked_div(p)?;
            u32::try_from(hz).ok()
        }
        _ => None,
    }
}

/// HCLK divider of the HPRE field (RCC_CFGR bits 7:4).
fn ahb_div(cfgr: u32) -> u32 {
    match (cfgr >> 4) & 0xF {
        0b1000 => 2,
        0b1001 => 4,
        0b1010 => 8,
        0b1011 => 16,
        0b1100 => 64,
        0b1101 => 128,
        0b1110 => 256,
        0b1111 => 512,
        _ => 1,
    }
}

/// APB1 divider of the PPRE1 field (RCC_CFGR bits 12:10).
fn apb1_div(cfgr: u32) -> u32 {
    match (cfgr >> 10) & 0b111 {
        0b100 => 2,
        0b101 => 4,
        0b110 => 8,
        0b111 => 16,
        _ => 1,
    }
}

/// The APB1 timers' clock (TIM2's) the registers give, `None` where
/// [`sysclk_hz`] has none.
pub fn apb1_timer_hz(r: &Regs, hse_hz: Option<u32>) -> Option<u32> {
    let hclk = sysclk_hz(r, hse_hz)?.checked_div(ahb_div(r.cfgr))?;
    let div = apb1_div(r.cfgr);
    let pclk = hclk.checked_div(div)?;
    match (r.timer_x4, div) {
        (false, 1) => Some(pclk),
        (false, _) => pclk.checked_mul(2),
        (true, 1 | 2 | 4) => Some(hclk),
        (true, _) => pclk.checked_mul(4),
    }
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects)]
mod tests {
    use super::*;

    /// RCC_PLLCFGR for source `hse`, M, N, P (2, 4, 6 or 8), Q 6.
    fn pll(hse: bool, m: u32, n: u32, p: u32) -> u32 {
        (u32::from(hse) << 22) | (6 << 24) | ((p / 2 - 1) << 16) | (n << 6) | m
    }

    /// RCC_CFGR with SWS = `sws`, HPRE /1, PPRE1 /4, PPRE2 /2.
    fn cfgr(sws: u32) -> u32 {
        (0b100 << 13) | (0b101 << 10) | (sws << 2) | sws
    }

    #[test]
    fn the_images_tree_gives_72_mhz() {
        // 8 MHz crystal / 4, x 144, / 2 = 144 MHz; APB1 / 4; timers x 2.
        let r = Regs {
            cfgr: cfgr(0b10),
            pllcfgr: pll(true, 4, 144, 2),
            timer_x4: false,
        };
        assert_eq!(sysclk_hz(&r, Some(8_000_000)), Some(144_000_000));
        assert_eq!(apb1_timer_hz(&r, Some(8_000_000)), Some(72_000_000));
        // 12 MHz crystal / 6 (the Octopus).
        let r = Regs {
            pllcfgr: pll(true, 6, 144, 2),
            ..r
        };
        assert_eq!(apb1_timer_hz(&r, Some(12_000_000)), Some(72_000_000));
        // The fallback tree: HSI / 8.
        let r = Regs {
            pllcfgr: pll(false, 8, 144, 2),
            ..r
        };
        assert_eq!(apb1_timer_hz(&r, None), Some(72_000_000));
    }

    #[test]
    fn a_timer_multiplier_left_set_doubles_the_tick() {
        // TIMPRE / TIMERSEL set with APB1 / 4: the timers run at HCLK.
        let r = Regs {
            cfgr: cfgr(0b10),
            pllcfgr: pll(true, 4, 144, 2),
            timer_x4: true,
        };
        assert_eq!(apb1_timer_hz(&r, Some(8_000_000)), Some(144_000_000));
        // With APB1 / 8 it is four times PCLK1 (18 MHz).
        let r = Regs {
            cfgr: (r.cfgr & !(0b111 << 10)) | (0b110 << 10),
            ..r
        };
        assert_eq!(apb1_timer_hz(&r, Some(8_000_000)), Some(72_000_000));
    }

    #[test]
    fn other_sources_and_dividers() {
        let base = Regs {
            cfgr: cfgr(0b00),
            pllcfgr: pll(true, 4, 144, 2),
            timer_x4: false,
        };
        // Still on the HSI (SWS): 16 / 4 x 2.
        assert_eq!(apb1_timer_hz(&base, Some(8_000_000)), Some(8_000_000));
        // On the HSE with APB1 / 1: the timers at PCLK1.
        let r = Regs {
            cfgr: 0b01 << 2,
            ..base
        };
        assert_eq!(apb1_timer_hz(&r, Some(8_000_000)), Some(8_000_000));
        assert_eq!(apb1_timer_hz(&r, None), None);
        // HPRE / 2 halves everything.
        let r = Regs {
            cfgr: cfgr(0b10) | (0b1000 << 4),
            ..base
        };
        assert_eq!(apb1_timer_hz(&r, Some(8_000_000)), Some(36_000_000));
        // P = 4.
        let r = Regs {
            cfgr: cfgr(0b10),
            pllcfgr: pll(true, 4, 144, 4),
            ..base
        };
        assert_eq!(apb1_timer_hz(&r, Some(8_000_000)), Some(36_000_000));
        // M below 2 and SWS = 11 are no clock.
        let r = Regs {
            cfgr: cfgr(0b10),
            pllcfgr: pll(true, 1, 144, 2),
            ..base
        };
        assert_eq!(apb1_timer_hz(&r, Some(8_000_000)), None);
        let r = Regs {
            cfgr: cfgr(0b11),
            ..base
        };
        assert_eq!(apb1_timer_hz(&r, Some(8_000_000)), None);
    }
}
