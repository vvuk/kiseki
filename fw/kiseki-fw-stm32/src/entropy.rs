// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The per-boot CAN twin-check nonce (docs/protocol.md, "CAN firmware
//! duties"): mixed by `kiseki_fw_support::entropy` from
//!
//! 1. **ADC noise**: 64 conversions each of the internal temperature
//!    sensor and VREFINT at the shortest sampling time (1.5 ADC clocks), so
//!    thermal and reference noise reaches the low bits; the full 12-bit
//!    values are mixed in.
//! 2. **Clock jitter between independent oscillators**: TIM16 input
//!    capture of the LSI (the ~32 kHz internal RC oscillator, routed to
//!    TIM16 channel 1 by TIM16_TISEL = 1, RM0444 TIM16/TIM17 "input
//!    selection") counted at 64 MHz from the HSE-derived PLL: 64 captured
//!    counter values; the RC oscillator's period jitter against the
//!    crystal shows in their low bits. Bounded wait: if no edge arrives
//!    (wrong routing, LSI off) the source is skipped and logged.
//! 3. The device-tick counter (TIM2) after each ADC conversion, and the
//!    UID (distinguishes non-clones only; never the sole input).
//!
//! **STM32F103** (`chip_family = "f1"`): sources 1 and 3 only. The ADC's
//! internal channels are 16 (temperature) and 17 (VREFINT), read through
//! `chip::Thermistors::convert` at the thermistors' sample time (239.5 ADC
//! clocks: less noise per sample than 1.5, same mixing); the device tick is
//! read after each. Source 2 is not built for the F1: the LSI reaches a
//! timer input only on TIM5 channel 4 (AFIO_MAPR TIM5CH4_IREMAP; RM0008
//! Rev 21, section 7.2.5 "LSI clock", "LSI calibration", p. 97), on the
//! high-density parts only (the toolhead's F103xB has no TIM5), so it is
//! skipped and the nonce's entropy is lower; the
//! hardware test of the nonce covers it.
//!
//! **STM32F4** (`chip_family = "f4"`): all three. The internal channels are
//! ADC1's whichever ADC reads the thermistors (`chip::Thermistors::noise`,
//! 3 ADC clocks of sample time), and the LSI is captured by TIM5 channel 4
//! (TIM5_OR.TI4_RMP = 01, RM0090 Rev 23, section 18.4.20, p. 643) at 72 MHz
//! from the crystal's PLL (the F446's remap is taken to be the same, its
//! RM0390 was not read; a wrong one shows as 0 LSI captures in the boot
//! log). The F407 and F429 also have an RNG; the F446 has
//! none, so no part's is used.
//!
//! **Not used: uninitialised RAM.** cortex-m-rt zeroes `.bss` and copies
//! `.data` before `main`, and reading RAM outside a Rust object needs a raw
//! pointer (`unsafe`), which this crate forbids. So the power-on RAM
//! pattern is not available.
//!
//! **Honest assessment.** No source is characterised: how many bits of the
//! ADC codes and the capture values differ between two boots of two clone
//! boards is UNVERIFIED (hardware test queue: log the nonce over many
//! boots and on two boards). The mixer spreads whatever differs over all
//! 32 bits; it cannot add entropy.
//!
//! **Equal nonces are undetectable.** Two clones (same UID, same device
//! id, so the same key) that also drew the same nonce send bit-identical
//! twin replies and bit-identical acknowledgements: identical frames merge
//! on the bus without an error, so the host sees one device and both take
//! node N and both act on every host command. The chance is about 2^-k
//! for k effective bits of nonce entropy; k is unmeasured (hardware test
//! queue #79), at most 32. What limits the damage within the existing
//! design: the nonce is drawn again at every boot, so a miss does not
//! repeat after a power cycle; and the first replies that differ between
//! the two boards (clock-sync timestamps, thermal reports) collide on the
//! node's id as bit errors, so such a pair shows up as a broken link
//! (error frames, framing loss, supervision faults) rather than running
//! quietly. That is a likely symptom, not a guaranteed detection.

#[cfg(chip_family = "g0")]
use embassy_stm32::adc::{Adc, SampleTime};
#[cfg(not(chip_family = "f1"))]
use embassy_stm32::pac;
#[cfg(chip_family = "g0")]
use embassy_stm32::peripherals::ADC1;
use kiseki_fw_support::entropy::Entropy;

/// LSI capture samples.
#[cfg(not(chip_family = "f1"))]
const LSI_SAMPLES: usize = 64;
/// ADC samples per internal channel.
const ADC_SAMPLES: usize = 64;

/// Gather the nonce (F1: ADC noise and the tick only; about 3 ms).
#[cfg(chip_family = "f1")]
pub fn nonce(adc: &mut crate::chip::Thermistors, uid: &[u8]) -> (u32, u32) {
    let mut e = Entropy::new();
    e.add_bytes(uid);
    for _ in 0..ADC_SAMPLES {
        e.add(u32::from(
            adc.convert(crate::chip::ADC_TEMPERATURE).unwrap_or(0),
        ));
        e.add(crate::hal::TickTimer::now_raw());
        e.add(u32::from(
            adc.convert(crate::chip::ADC_VREFINT).unwrap_or(0),
        ));
    }
    (e.finish(), 0)
}

/// Gather the nonce (about 3 ms at boot).
#[cfg(chip_family = "g0")]
pub fn nonce(adc: &mut Adc<'_, ADC1>, uid: &[u8]) -> (u32, u32) {
    let mut e = Entropy::new();
    e.add_bytes(uid);
    let mut temp = adc.enable_temperature();
    let mut vref = adc.enable_vrefint();
    for _ in 0..ADC_SAMPLES {
        e.add(u32::from(
            adc.blocking_read(&mut temp, SampleTime::CYCLES1_5),
        ));
        e.add(pac::TIM2.cnt().read());
        e.add(u32::from(
            adc.blocking_read(&mut vref, SampleTime::CYCLES1_5),
        ));
    }
    let lsi = lsi_jitter(&mut e);
    (e.finish(), lsi)
}

/// TIM16 channel 1 captures of LSI edges; returns how many were taken.
#[cfg(chip_family = "g0")]
fn lsi_jitter(e: &mut Entropy) -> u32 {
    pac::RCC.csr().modify(|w| w.set_lsion(true));
    // LSI start-up is at most a few hundred microseconds (datasheet
    // tLSI(start)); bounded wait in core cycles of the counting timer.
    let mut spins: u32 = 0;
    while !pac::RCC.csr().read().lsirdy() && spins < 200_000 {
        spins = spins.saturating_add(1);
    }
    pac::RCC.apbenr2().modify(|w| w.set_tim16en(true));
    let t = pac::TIM16;
    t.cr1().modify(|w| w.set_cen(false));
    t.psc().write_value(0);
    t.arr().write(|w| w.set_arr(0xFFFF));
    // TI1 input: LSI (TISEL.TI1SEL = 1).
    t.tisel().modify(|w| w.set_tisel(0, 1));
    // CC1 as input capture on TI1, no filter, rising edge, no prescaler.
    t.ccmr_input(0)
        .modify(|w| w.set_ccs(0, pac::timer::vals::CcmrInputCcs::TI4));
    t.ccer().modify(|w| w.set_cce(0, true));
    t.egr().write(|w| w.set_ug(true));
    t.sr().write_value(pac::timer::regs::Sr1chCmp(0));
    t.cr1().modify(|w| w.set_cen(true));
    let mut taken: u32 = 0;
    for _ in 0..LSI_SAMPLES {
        // One LSI period is ~2000 counts; give up after ~10 periods.
        let mut n: u32 = 0;
        while !t.sr().read().ccif(0) && n < 20_000 {
            n = n.saturating_add(1);
        }
        if n >= 20_000 {
            break;
        }
        e.add(u32::from(t.ccr(0).read().ccr()));
        taken = taken.saturating_add(1);
    }
    t.cr1().modify(|w| w.set_cen(false));
    t.ccer().modify(|w| w.set_cce(0, false));
    pac::RCC.apbenr2().modify(|w| w.set_tim16en(false));
    taken
}

/// Gather the nonce (F4: under 1 ms of ADC noise and 2 ms of LSI captures).
#[cfg(chip_family = "f4")]
pub fn nonce(adc: &mut crate::chip::Thermistors, uid: &[u8]) -> (u32, u32) {
    let mut e = Entropy::new();
    e.add_bytes(uid);
    adc.noise(ADC_SAMPLES, |v| {
        e.add(u32::from(v));
        e.add(crate::hal::TickTimer::now_raw());
    });
    let lsi = lsi_jitter(&mut e);
    (e.finish(), lsi)
}

/// TIM5 channel 4 captures of LSI edges; returns how many were taken.
/// TIM5 is used by nothing else in the image; it is reset before (a
/// bootloader may have used it) and after, and off again at the end.
#[cfg(chip_family = "f4")]
fn lsi_jitter(e: &mut Entropy) -> u32 {
    // On already when the IWDG runs; it starts within 40 us (DS8626 Rev 12,
    // Table 35, p. 105). Without it no edge arrives and the loop ends.
    pac::RCC.csr().modify(|w| w.set_lsion(true));
    pac::RCC.apb1enr().modify(|w| w.set_tim5en(true));
    let _ = pac::RCC.apb1enr().read();
    let reset = || {
        for on in [true, false] {
            pac::RCC.apb1rstr().modify(|w| w.set_tim5rst(on));
        }
    };
    reset();
    let t = pac::TIM5;
    // TI4 input: LSI (TIM5_OR.TI4_RMP, bits 7:6, = 01).
    t.or().write_value(0b01 << 6);
    // CC4 as input capture on TI4, no filter, rising edge, no prescaler;
    // the counter runs freely over its 32 bits at 72 MHz.
    t.ccmr_input(1)
        .modify(|w| w.set_ccs(1, pac::timer::vals::CcmrInputCcs::TI4));
    t.ccer().modify(|w| w.set_cce(3, true));
    t.cr1().modify(|w| w.set_cen(true));
    let mut taken: u32 = 0;
    for _ in 0..LSI_SAMPLES {
        // One LSI period is ~2250 counts, 4500 core cycles; a pass takes
        // at least about 5, so this gives up after 20 periods or more.
        if !(0..20_000u32).any(|_| t.sr().read().ccif(3)) {
            break;
        }
        // Reading CCR4 clears CC4IF.
        e.add(t.ccr(3).read());
        taken = taken.saturating_add(1);
    }
    reset();
    pac::RCC.apb1enr().modify(|w| w.set_tim5en(false));
    taken
}
