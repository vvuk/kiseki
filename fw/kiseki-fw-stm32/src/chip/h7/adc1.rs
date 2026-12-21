// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Thermistors on ADC1 (16 bit; boards whose thermistor pins are
//! ADC12_INPx inputs: the Manta M8P V2.0, every STM32H743 and
//! STM32H750 board: the Sovol Zero main board). Built when `build.rs` sets `cfg(h7_adc = "adc1")`
//! (`kiseki_fw_support::chip::h7_thermistor_adc`).
//!
//! **STM32H743 and STM32H750** (one die; RM0433 Rev 9, chapter 25 "Analog-to-digital converters
//! (ADC)"; DS12556 Rev 8): their build reads DBGMCU_IDC.REV_ID first
//! (§60.5.8, p. 3195: 0x1003 revision Y, 0x2003 revision V) and leaves
//! ADC1 out of service on any other value. On both revisions every
//! register and bit used below is as on the H723 except BOOST
//! (`kiseki_fw_support::adc_seq::h7_adc12_cr::h743_boost`, host-tested):
//! RES = 000 is 16 bit (§25.6.4, p. 1016); SMP = 101 is 64.5 clocks
//! (§25.6.6, p. 1019); CCR CKMODE = 00 and PRESC as below (§25.7.2,
//! p. 1039); the linearity calibration with ADCALLIN (bit 16) and
//! LINCALRDYW1..6 (CR bits 27:22) on both layouts.
//!
//! * **Revision V**: ADC_CR with BOOST\[1:0\] at bits 9:8, the same four
//!   ranges (§25.6.3, pp. 1007, 1009), written 10 as on the H723; the
//!   kernel clock divided by 2 for the analog block (§25.4.3, p. 920).
//! * **Revision Y**: one BOOST bit at bit 8, bits 15:9 reserved (§25.6.3,
//!   pp. 1003-1005): BOOST = 1 ("must be used when ADC clock > 20 MHz";
//!   0 only saves power below that), bit 9 written 0 and not checked. No
//!   divide-by-2 for the analog block on revision Y (§25.4.3, pp. 921-922),
//!   so the ADC runs at 16 MHz: within fADC max 20 MHz (BOOST = 0) and
//!   36 MHz (BOOST = 1) (DS12556 Rev 8 Table 75, p. 156). Sample time
//!   64.5 clocks = 4 µs, conversion about 4.6 µs; tCAL 165 010 clocks =
//!   10.3 ms (Table 75, p. 157), inside the 60 ms bound. LDORDY is a
//!   revision V feature (Table 206 note 1, p. 917): on revision Y the
//!   1 ms LDORDY wait below ends with its warning, after which bring-up
//!   continues as designed.
//!
//! RM0468 Rev 3, chapter 28 "Analog-to-digital converters (ADC1/ADC2)";
//! DS13313 Rev 5, section 6.3.21, Table 80 "16-bit ADC characteristics"
//! (pp. 162-165). Whole-register writes through the PAC's raw values, as
//! for ADC3; no `unsafe`.
//!
//! * **Clock.** Kernel clock per_ck = HSI 64 MHz (`rcc.mux.adcsel = PER`,
//!   shared with ADC3: RCC_D3CCIPR.ADCSEL, RM0468 8.7.21, p. 397), asynchronous
//!   (ADC12_CCR.CKMODE = 00), PRESC /4: 16 MHz into the ADC, which divides
//!   it by 2 again for the analog block (RM0468 28.7.2, CKMODE note):
//!   8 MHz. BOOST = 10 (12.5 to 25 MHz; RM0468 28.6.3, DS13313 Table 80
//!   fADC) holds for either reading of "ADC clock" (16 or 8 MHz): a higher
//!   BOOST than needed only costs supply current.
//! * **Bring-up** (RM0468 28.4.6, 28.4.8, 28.4.9): ADC1/2 block reset,
//!   CCR while disabled, DEEPPWD = 0, ADVREGEN = 1, wait 10 µs
//!   (tADCVREG_STUP max, Table 80), then LDORDY (ADC_ISR bit 12, RM0468
//!   28.6.1, p. 1057; 28.4.6, p. 983) polled for up to 1 ms. RM0468 refers
//!   to 28.3 "for the availability of the LDO regulator status" and Table
//!   220 there has no LDO row, so a LDORDY that never sets is logged as a
//!   warning, not a failure: by then the regulator has had 100 times its
//!   startup time (hwtest 272 records the bit). Offset and linearity
//!   calibration (ADCALDIF = 0, ADCALLIN = 1; tCAL 165 010 ADC clocks,
//!   20.6 ms at 8 MHz, bound 60 ms), CFGR/CFGR2/DIFSEL/SMPR/PCSEL while
//!   disabled, then ADEN by read-modify-write of CR (the LINCALRDYW1..6
//!   bits, bits 27:22, written back as read: RM0468 28.4.8 allows toggling
//!   only one of them at a time, p. 989), ADRDY. Every configuration
//!   register is then read back, and all six LINCALRDYWx bits must read 1
//!   (set by the linearity calibration, untouched since; RM0468 28.6.3,
//!   pp. 1062-1063); a mismatch leaves the ADC out of service like a step
//!   that did not complete.
//! * **Conversion**: 16-bit (RES = 000), right aligned, no offset, no
//!   oversampling (CFGR2 = 0): DR holds 0..=65535, reported as 12 bit
//!   (`kiseki_fw_support::adc_seq::wire_value`); a DR value wider than 16
//!   bits is discarded, never truncated into a reading, and counts as a
//!   failure (`Failure::Width`) towards the out-of-service latch.
//! * **Sample time** 64.5 ADC clocks (8 µs at 8 MHz; conversion about
//!   9 µs, five channels about 46 µs of the millisecond). The input is
//!   0.1 µF at the pin behind 4.7 kΩ + 2 x 2.37 kΩ (board file, [SCH p. 4]):
//!   the capacitor, not the resistors, charges the 4 pF sampling capacitor
//!   (Table 80 CADC), a charge-sharing error of 4e-5 of the step from the
//!   previous channel; with one conversion per channel per ms and the
//!   reservoir recovering with tau <= 0.1 µF x 9.44 kΩ = 0.94 ms, the
//!   worst case settles at about 0.25 LSB at 12 bit, so the sample time
//!   only has to settle the internal switch path.
//! * **Channel preselection**: ADC_PCSEL holds every channel used
//!   (RM0468 28.4.12: required before a channel is converted).
//!
//! A failed conversion (timeout, overrun, channel read-back, width, init) gives
//! no value: `read` returns `None`, the channel's published sample stays
//! old, and fw-core's stale rule reports `SensorStale` and turns the
//! heaters off (`kiseki_fw_support::adc_seq`, `adc.rs`).

use super::{AnalogIn, wait_us};
use crate::board;
use crate::hal::TickTimer;
use embassy_stm32::Peri;
use embassy_stm32::pac;
use embassy_stm32::pac::adc::regs;
use embassy_stm32::peripherals::ADC1;
use kiseki_fw_support::adc_seq::h7_adc12_cr;
use kiseki_fw_support::adc_seq::{CR_ADSTART, CR_ADSTP};

// ADC1 register bits (RM0468 Rev 3, 28.6.1 ADC_ISR, 28.6.3 ADC_CR,
// 28.6.4 ADC_CFGR, 28.7.2 ADCx_CCR).
const ISR_ADRDY: u32 = 1 << 0;
const ISR_LDORDY: u32 = 1 << 12;
const CR_ADEN: u32 = h7_adc12_cr::ADEN;
/// BOOST = 10: ADC clock 12.5 to 25 MHz (see the module docs); the
/// STM32H743 and H750 pick their own by silicon revision.
#[cfg(not(h7_part = "h743"))]
const CR_BOOST: h7_adc12_cr::Boost = h7_adc12_cr::BOOST_2BIT_10;
const CR_ADCALLIN: u32 = 1 << 16;
const CR_ADVREGEN: u32 = 1 << 28;
const CR_DEEPPWD: u32 = 1 << 29;
const CR_ADCAL: u32 = 1 << 31;
/// CR bits that act when written 1 (ADDIS, ADSTART, JADSTART, ADSTP,
/// JADSTP, ADCAL): written 0 unless asked for.
const CR_ACTION_BITS: u32 = h7_adc12_cr::ACTION_BITS;
/// CFGR: JQDIS (reset value), OVRMOD (a late read never stalls), RES = 000
/// (16 bit), right aligned, single conversion, software trigger, DR only
/// (DMNGT = 00).
const CFGR: u32 = (1 << 31) | (1 << 12);
/// CCR: CKMODE = 00 (asynchronous kernel clock), PRESC = 0010 (/4),
/// independent mode.
const CCR: u32 = 0b0010 << 18;
/// Sample time code 101: 64.5 ADC clocks (RM0468 28.6.6).
const SMP: u32 = 0b101;
/// ADC1 resolution (bits).
const BITS: u8 = 16;

/// EOC bound 200 µs (one conversion about 9 µs); ADSTP bound 100 µs.
const EOC_TICKS: u32 = 200 * (crate::hal::TICK_HZ / 1_000_000);
const STOP_TICKS: u32 = 100 * (crate::hal::TICK_HZ / 1_000_000);
/// Calibration bound (about 20.6 ms expected, see the module docs).
const CAL_US: u32 = 60_000;

/// The thermistor inputs on ADC1 (16 bit, reported as 12).
pub struct Thermistors {
    _adc: Peri<'static, ADC1>,
    pins: [AnalogIn; board::ADC_COUNT],
    seq: kiseki_fw_support::adc_seq::Sequencer,
    reported_ready: bool,
}

/// SMPR1, SMPR2 and PCSEL for `chans` (channels 0..=19; others ignored,
/// `build.rs` only emits table channels).
fn channel_config(chans: impl Iterator<Item = u8>) -> (u32, u32, u32) {
    let (mut smpr1, mut smpr2, mut pcsel) = (0u32, 0u32, 0u32);
    for ch in chans {
        match ch {
            0..=9 => smpr1 |= SMP << (3 * u32::from(ch)),
            10..=19 => smpr2 |= SMP << (3 * (u32::from(ch) - 10)),
            _ => continue,
        }
        pcsel |= 1 << ch;
    }
    (smpr1, smpr2, pcsel)
}

impl Thermistors {
    /// Bring up ADC1 (module docs). A step that does not complete, or a
    /// configuration that does not read back, leaves it not ready: every
    /// read is then `None` (fw-core reports the channels as stale and
    /// nothing heats).
    pub fn new(adc: Peri<'static, ADC1>, pins: [AnalogIn; board::ADC_COUNT]) -> Self {
        let mut s = Self {
            _adc: adc,
            pins,
            seq: kiseki_fw_support::adc_seq::Sequencer::new(false, EOC_TICKS, STOP_TICKS),
            reported_ready: false,
        };
        let ready = s.init();
        s.seq = kiseki_fw_support::adc_seq::Sequencer::new(ready.is_ok(), EOC_TICKS, STOP_TICKS);
        s.reported_ready = ready.is_ok();
        if let Err(step) = ready {
            defmt::error!("ADC1 did not come up ({}): no thermistor readings", step);
        }
        s
    }

    fn init(&mut self) -> Result<(), &'static str> {
        // STM32H743/H750: ADC_CR's BOOST by silicon revision, V or Y only
        // (module docs).
        #[cfg(h7_part = "h743")]
        let boost = {
            let rev = pac::DBGMCU.idc().read().rev_id();
            match h7_adc12_cr::h743_boost(rev) {
                Some(b) => {
                    defmt::info!("ADC1: STM32H743/H750 silicon revision {=u16:#06x}", rev);
                    b
                }
                None => {
                    defmt::error!(
                        "ADC1: STM32H743/H750 silicon revision {=u16:#06x}, neither Y (0x1003) nor V (0x2003): ADC_CR layout unknown",
                        rev
                    );
                    return Err("STM32H743/H750 silicon revision is neither Y nor V");
                }
            }
        };
        #[cfg(not(h7_part = "h743"))]
        let boost = CR_BOOST;
        let rcc = pac::RCC;
        rcc.ahb1enr().modify(|w| w.set_adc12en(true));
        let _ = rcc.ahb1enr().read();
        // Whatever a bootloader left: the ADC1/2 block to its reset state
        // (DEEPPWD = 1, everything disabled).
        rcc.ahb1rstr().modify(|w| w.set_adc12rst(true));
        rcc.ahb1rstr().modify(|w| w.set_adc12rst(false));
        let _ = rcc.ahb1rstr().read();
        let adc = pac::ADC1;
        pac::ADC12_COMMON
            .ccr()
            .write_value(pac::adccommon::regs::Ccr(CCR));
        // Out of deep power-down, regulator on, then tADCVREG_STUP.
        adc.cr().write_value(regs::Cr(0));
        adc.cr().write_value(regs::Cr(CR_ADVREGEN));
        wait_us(10, || false);
        let ldordy = wait_us(1_000, || adc.isr().read().0 & ISR_LDORDY != 0);
        if !ldordy {
            defmt::warn!("ADC1: LDORDY not set 1 ms after ADVREGEN (continuing)");
        }
        // Single-ended offset + linearity calibration (ADEN = 0): the mode
        // bits and BOOST first, then ADCAL.
        // (Whole-register writes are fine up to here: the LINCALRDYWx bits
        // are 0 since the block reset and written 0, no toggle.)
        let cal_mode = CR_ADVREGEN | boost.bits | CR_ADCALLIN;
        adc.cr().write_value(regs::Cr(cal_mode));
        adc.cr().write_value(regs::Cr(cal_mode | CR_ADCAL));
        if !wait_us(CAL_US, || adc.cr().read().0 & CR_ADCAL == 0) {
            return Err("calibration did not end");
        }
        // At least 4 ADC clocks between the end of calibration and ADEN.
        wait_us(2, || false);
        let (smpr1, smpr2, pcsel) = channel_config(self.pins.iter().map(|p| p.ch));
        adc.cfgr().write_value(regs::Cfgr(CFGR));
        adc.cfgr2().write_value(regs::Cfgr2(0));
        adc.difsel().write_value(regs::Difsel(0));
        adc.smpr(0).write_value(regs::Smpr(smpr1));
        adc.smpr(1).write_value(regs::Smpr(smpr2));
        adc.pcsel().write_value(regs::Pcsel(pcsel));
        adc.isr().write_value(regs::Isr(ISR_ADRDY));
        let cr = adc.cr().read().0;
        adc.cr().write_value(regs::Cr(h7_adc12_cr::enable(cr)));
        if !wait_us(10_000, || adc.isr().read().0 & ISR_ADRDY != 0) {
            return Err("ADRDY not set");
        }
        // Everything as programmed, or no readings at all.
        let cr = adc.cr().read().0;
        // For hwtest 272: LINCALRDYW1..6 are CR bits 27:22.
        defmt::info!("ADC1: CR {=u32:#010x} after ADRDY, LDORDY {}", cr, ldordy);
        let held = cr & (CR_DEEPPWD | CR_ADVREGEN | boost.mask | CR_ADEN | CR_ACTION_BITS);
        let ok = held == (CR_ADVREGEN | boost.bits | CR_ADEN)
            && pac::ADC12_COMMON.ccr().read().0 == CCR
            && adc.cfgr().read().0 == CFGR
            && adc.cfgr2().read().0 == 0
            && adc.difsel().read().0 == 0
            && adc.smpr(0).read().0 == smpr1
            && adc.smpr(1).read().0 == smpr2
            && adc.pcsel().read().0 == pcsel;
        if !ok {
            return Err("configuration did not read back");
        }
        if !h7_adc12_cr::linearity_kept(cr) {
            return Err("linearity calibration bits not all set");
        }
        Ok(())
    }

    /// One conversion of channel `i` as a 12-bit value; `None` if ADC1 is
    /// out of service or this conversion failed (timeout: stopped and
    /// discarded; overrun; channel read-back mismatch; a DR value wider
    /// than 16 bits). The sequencing rules are `kiseki_fw_support::adc_seq`
    /// (host-tested).
    pub fn read(&mut self, i: usize) -> Option<u16> {
        let ch = self.pins.get(i)?.ch;
        match self.seq.convert_wire(&mut Adc1Regs, ch, BITS) {
            Ok(v) => Some(v),
            Err(why) => {
                if why == kiseki_fw_support::adc_seq::Failure::Width {
                    defmt::warn!(
                        "ADC1: result wider than 16 bit on channel {}, discarded",
                        ch
                    );
                }
                if !self.seq.is_ready() && self.reported_ready {
                    self.reported_ready = false;
                    defmt::error!("ADC1 out of service ({}): no thermistor readings", &why);
                }
                None
            }
        }
    }
}

/// ADC1 register access for `kiseki_fw_support::adc_seq`.
struct Adc1Regs;

/// Read-modify-write of ADC1 CR: every other bit keeps its value
/// (DEEPPWD, ADVREGEN, BOOST, ADCALLIN, ADEN; LINCALRDYWx written back as
/// read, which is no toggle), plus the one action bit `bit`.
fn cr_set(bit: u32) {
    let cr = pac::ADC1.cr().read().0;
    pac::ADC1
        .cr()
        .write_value(regs::Cr((cr & !CR_ACTION_BITS) | bit));
}

impl kiseki_fw_support::adc_seq::AdcRegs for Adc1Regs {
    fn isr(&mut self) -> u32 {
        pac::ADC1.isr().read().0
    }
    fn clear_isr(&mut self, bits: u32) {
        pac::ADC1.isr().write_value(regs::Isr(bits));
    }
    fn cr(&mut self) -> u32 {
        pac::ADC1.cr().read().0
    }
    fn start(&mut self) {
        cr_set(CR_ADSTART);
    }
    fn stop(&mut self) {
        cr_set(CR_ADSTP);
    }
    fn set_channel(&mut self, ch: u8) {
        // SQR1: one conversion (L = 0), SQ1 = ch (bits 10:6; RM0468 28.6.11).
        pac::ADC1
            .sqr1()
            .write_value(regs::Sqr1(u32::from(ch & 0x1F) << 6));
    }
    fn channel(&mut self) -> u8 {
        ((pac::ADC1.sqr1().read().0 >> 6) & 0x1F) as u8
    }
    fn dr(&mut self) -> u32 {
        pac::ADC1.dr().read().0
    }
    fn now(&mut self) -> u32 {
        TickTimer::now_raw()
    }
}
