// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One software-started conversion at a time on an STM32 "ADC v3/v4"
//! style ADC (the H723's ADC3 and ADC1), with every failure discarded
//! (no_std, host-testable through [`AdcRegs`]).
//!
//! The hazard this exists for: a conversion that outlives its wait. If
//! the wait for EOC gives up and the conversion keeps running, it sets
//! EOC later; the next channel's start then sees that stale EOC at once
//! and reads the previous channel's result, and from then on every
//! channel reads its predecessor's value: fresh data, a rising sequence
//! number, a heater regulated against the wrong thermistor. The rules
//! here make that impossible:
//!
//! 1. Before every start, the ADC must be idle (ADSTART = 0; otherwise
//!    the running conversion is stopped first) and EOC, EOS and OVR are
//!    cleared, so the EOC waited for can only come from this conversion.
//! 2. The channel register is read back; a mismatch is a failure.
//! 3. EOC is waited for with a bound. On timeout the conversion is
//!    stopped (ADSTP, ADSTART = 0 waited for with a bound), the flags are
//!    cleared and nothing is returned for this channel. If the stop does
//!    not complete, the ADC is never used again ([`Sequencer::is_ready`]
//!    false).
//! 4. DR is read only after a fresh EOC with no OVR (OVR = a second
//!    result overwrote the first: discarded).
//! 5. [`MAX_CONSECUTIVE_FAILURES`] failures in a row (any channel) take
//!    the ADC out of service for good. A single failure is a transient:
//!    the next conversion runs normally.
//!
//! A conversion that returns nothing leaves that channel's published
//! sample unchanged, so fw-core's stale-sample rule turns the heaters off
//! if it persists (`fw/kiseki-fw-stm32/src/adc.rs`).

/// ISR bits.
pub const ISR_EOC: u32 = 1 << 2;
/// End of sequence.
pub const ISR_EOS: u32 = 1 << 3;
/// Overrun.
pub const ISR_OVR: u32 = 1 << 4;
/// CR bits (besides the ones the chip code keeps set: ADEN, ADVREGEN).
pub const CR_ADSTART: u32 = 1 << 2;
/// Stop the regular conversion.
pub const CR_ADSTP: u32 = 1 << 4;

/// Failures in a row after which the ADC is taken out of service.
pub const MAX_CONSECUTIVE_FAILURES: u8 = 16;

/// Register access the sequencer needs. `start`/`stop` write CR with the
/// chip's enable bits kept (ADEN, ADVREGEN) plus ADSTART or ADSTP.
pub trait AdcRegs {
    /// ISR.
    fn isr(&mut self) -> u32;
    /// Write-1-to-clear ISR bits.
    fn clear_isr(&mut self, bits: u32);
    /// CR.
    fn cr(&mut self) -> u32;
    /// Set ADSTART.
    fn start(&mut self);
    /// Set ADSTP.
    fn stop(&mut self);
    /// One regular conversion of `ch` (SQR1: L = 0, SQ1 = ch).
    fn set_channel(&mut self, ch: u8);
    /// SQ1 read back.
    fn channel(&mut self) -> u8;
    /// DR.
    fn dr(&mut self) -> u32;
    /// A free-running tick counter (wrapping).
    fn now(&mut self) -> u32;
}

/// Why a conversion gave nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Failure {
    /// Out of service (init failed, a stop that did not stop, or too many
    /// failures in a row).
    NotReady,
    /// A conversion before this one was still running and did not stop.
    Busy,
    /// SQR1 did not read back the channel.
    Channel,
    /// No EOC within the bound (stopped and discarded).
    Timeout,
    /// OVR set: more than one result since the start (discarded).
    Overrun,
    /// DR held a value wider than the resolution ([`wire_value`] refused
    /// it: a configuration that is not the one programmed).
    Width,
}

/// The conversion state across calls.
#[derive(Debug)]
pub struct Sequencer {
    ready: bool,
    failures: u8,
    /// EOC wait bound in [`AdcRegs::now`] ticks.
    eoc_ticks: u32,
    /// ADSTP completion bound in ticks.
    stop_ticks: u32,
}

fn wait<R: AdcRegs>(r: &mut R, ticks: u32, mut done: impl FnMut(&mut R) -> bool) -> bool {
    let t0 = r.now();
    loop {
        if done(r) {
            return true;
        }
        if r.now().wrapping_sub(t0) > ticks {
            // One last look: the bound may have passed while preempted.
            return done(r);
        }
    }
}

impl Sequencer {
    /// `ready`: the ADC came up. Bounds in [`AdcRegs::now`] ticks.
    pub fn new(ready: bool, eoc_ticks: u32, stop_ticks: u32) -> Self {
        Self {
            ready,
            failures: 0,
            eoc_ticks,
            stop_ticks,
        }
    }

    /// Whether conversions still run.
    pub fn is_ready(&self) -> bool {
        self.ready
    }

    /// Stop a running conversion; `false` if ADSTART stays set.
    fn idle<R: AdcRegs>(&mut self, r: &mut R) -> bool {
        if r.cr() & CR_ADSTART == 0 {
            return true;
        }
        r.stop();
        let stopped = wait(r, self.stop_ticks, |r| r.cr() & CR_ADSTART == 0);
        r.clear_isr(ISR_EOC | ISR_EOS | ISR_OVR);
        stopped
    }

    fn fail(&mut self, f: Failure) -> Failure {
        self.failures = self.failures.saturating_add(1);
        if self.failures >= MAX_CONSECUTIVE_FAILURES {
            self.ready = false;
        }
        f
    }

    /// One conversion of `ch`: its raw DR value, or why there is none.
    pub fn convert<R: AdcRegs>(&mut self, r: &mut R, ch: u8) -> Result<u32, Failure> {
        let v = self.convert_raw(r, ch)?;
        self.failures = 0;
        Ok(v)
    }

    /// One conversion of `ch` at `bits` resolution as the wire's 12-bit
    /// value ([`wire_value`]). A DR value that does not fit is
    /// [`Failure::Width`] and counts towards
    /// [`MAX_CONSECUTIVE_FAILURES`] like any other failure, so a
    /// persistent wrong configuration takes the ADC out of service.
    pub fn convert_wire<R: AdcRegs>(
        &mut self,
        r: &mut R,
        ch: u8,
        bits: u8,
    ) -> Result<u16, Failure> {
        let dr = self.convert_raw(r, ch)?;
        match wire_value(dr, bits) {
            Some(v) => {
                self.failures = 0;
                Ok(v)
            }
            None => Err(self.fail(Failure::Width)),
        }
    }

    /// A conversion without touching the failure count on success.
    fn convert_raw<R: AdcRegs>(&mut self, r: &mut R, ch: u8) -> Result<u32, Failure> {
        if !self.ready {
            return Err(Failure::NotReady);
        }
        if !self.idle(r) {
            self.ready = false;
            return Err(Failure::Busy);
        }
        r.clear_isr(ISR_EOC | ISR_EOS | ISR_OVR);
        r.set_channel(ch);
        if r.channel() != ch {
            return Err(self.fail(Failure::Channel));
        }
        r.start();
        if !wait(r, self.eoc_ticks, |r| r.isr() & ISR_EOC != 0) {
            if !self.idle(r) {
                self.ready = false;
                return Err(Failure::NotReady);
            }
            return Err(self.fail(Failure::Timeout));
        }
        if r.isr() & ISR_OVR != 0 {
            let _ = r.dr();
            r.clear_isr(ISR_EOC | ISR_EOS | ISR_OVR);
            return Err(self.fail(Failure::Overrun));
        }
        let v = r.dr();
        r.clear_isr(ISR_EOC | ISR_EOS);
        Ok(v)
    }
}

/// Rule 5 on its own, for a chip module that drives an ADC of another
/// register model (the STM32F4's SR/CR2 ADC, `chip/f4.rs`): after
/// [`MAX_CONSECUTIVE_FAILURES`] failed conversions in a row the ADC is
/// out of service for good and is not started again, so a dead ADC costs
/// its bounded wait only that many times, not on every read for the life
/// of the image.
#[derive(Debug, Default)]
pub struct FailureStreak {
    failures: u8,
}

impl FailureStreak {
    /// A fresh count (the ADC in service).
    pub const fn new() -> Self {
        Self { failures: 0 }
    }

    /// Whether conversions still run.
    pub fn in_service(&self) -> bool {
        self.failures < MAX_CONSECUTIVE_FAILURES
    }

    /// Count one conversion's outcome; `true` exactly when this failure
    /// took the ADC out of service (for a single log line).
    pub fn record(&mut self, ok: bool) -> bool {
        if !self.in_service() {
            return false;
        }
        if ok {
            self.failures = 0;
            return false;
        }
        self.failures = self.failures.saturating_add(1);
        !self.in_service()
    }
}

/// H723 ADC1/ADC2 CR bits the bring-up checks (RM0468 Rev 3, 28.6.3
/// ADC_CR, pp. 1062-1064), and the STM32H743's and H750's per revision (RM0433 Rev
/// 9 §25.6.3: the same bits but BOOST).
pub mod h7_adc12_cr {
    /// ADC enable.
    pub const ADEN: u32 = 1 << 0;
    /// ADDIS, ADSTART, JADSTART, ADSTP, JADSTP (bits 5:1) and ADCAL
    /// (bit 31): act when written 1.
    pub const ACTION_BITS: u32 = 0b11_1110 | (1 << 31);
    /// LINCALRDYW1..6 (bits 27:22): set by hardware when a linearity
    /// calibration completes; clearing one with ADEN = 1 starts a transfer
    /// of a linearity-factor word, setting one a write of CALFACT2 into
    /// the analog block, and software may toggle only one at a time
    /// (RM0468 28.4.8 notes, p. 989). The bring-up never writes them
    /// other than as read.
    pub const LINCALRDYW_ALL: u32 = 0b11_1111 << 22;

    /// The CR value that enables the ADC from `cr` (read just before):
    /// every bit kept as read (DEEPPWD, ADVREGEN, BOOST, ADCALLIN and the
    /// LINCALRDYWx bits: no toggle) except the action bits, written 0,
    /// plus ADEN.
    pub fn enable(cr: u32) -> u32 {
        (cr & !ACTION_BITS) | ADEN
    }

    /// After an ADCALLIN = 1 calibration and ADEN, all six LINCALRDYWx
    /// bits must still read 1 (nothing toggled them); anything else is a
    /// bring-up failure.
    pub fn linearity_kept(cr: u32) -> bool {
        cr & LINCALRDYW_ALL == LINCALRDYW_ALL
    }

    /// The BOOST field of ADC_CR: the bits that hold it (`mask`) and the
    /// value written there (`bits`), both in CR position.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Boost {
        pub mask: u32,
        pub bits: u32,
    }

    /// BOOST\[1:0\] at bits 9:8 = 10 (12.5 to 25 MHz): the H723 (RM0468
    /// Rev 3, 28.6.3) and STM32H750 revision V (RM0433 Rev 9 §25.6.3,
    /// pp. 1007, 1009).
    pub const BOOST_2BIT_10: Boost = Boost {
        mask: 0b11 << 8,
        bits: 0b10 << 8,
    };

    /// DBGMCU_IDC.REV_ID of STM32H742/743/750 revision Y and V (RM0433
    /// Rev 9 §60.5.8, p. 3195).
    pub const H743_REV_Y: u16 = 0x1003;
    pub const H743_REV_V: u16 = 0x2003;

    /// The STM32H743's and H750's BOOST field for silicon revision `rev_id`, or
    /// `None` for a revision whose ADC_CR layout is not known here (ADC1
    /// then stays out of service). Revision V: BOOST\[1:0\] = 10 at bits
    /// 9:8. Revision Y: one BOOST bit at bit 8, bit 9 reserved (RM0433
    /// Rev 9 §25.6.3, pp. 1003-1005), written 1 (allowed at any ADC clock
    /// up to 36 MHz, required above 20 MHz; DS12556 Rev 8 Table 75,
    /// p. 156).
    pub fn h743_boost(rev_id: u16) -> Option<Boost> {
        match rev_id {
            H743_REV_V => Some(BOOST_2BIT_10),
            H743_REV_Y => Some(Boost {
                mask: 1 << 8,
                bits: 1 << 8,
            }),
            _ => None,
        }
    }
}

/// A DR value of a `bits`-resolution right-aligned conversion (no offset,
/// no shift, no oversampling) as the wire's 12-bit value, or `None` if it
/// does not fit in `bits` (DR wider than the resolution: a configuration
/// that is not the one programmed, discarded rather than truncated into a
/// plausible reading).
pub fn wire_value(dr: u32, bits: u8) -> Option<u16> {
    if !(1..=16).contains(&bits) || dr >> bits != 0 {
        return None;
    }
    Some(crate::clock::adc_to_12bit(dr as u16, bits))
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]
mod tests {
    use super::*;

    /// A simulated ADC: a started conversion of channel `ch` ends `delay`
    /// ticks later with value `100 + ch` (an EOC while EOC is already set
    /// sets OVR). Every register access advances time by one tick.
    struct Sim {
        t: u32,
        isr: u32,
        running: Option<(u8, u32)>,
        dr: u32,
        sqr: u8,
        /// Delay of each next conversion (front first), else `normal`.
        delays: Vec<u32>,
        normal: u32,
        /// ADSTP does nothing.
        stuck: bool,
        /// SQR1 writes are ignored.
        sqr_broken: bool,
        /// Each conversion produces two results (for OVR).
        double: bool,
    }

    impl Sim {
        fn new() -> Self {
            Self {
                t: 0,
                isr: 0,
                running: None,
                dr: 0,
                sqr: 0,
                delays: Vec::new(),
                normal: 5,
                stuck: false,
                sqr_broken: false,
                double: false,
            }
        }
        fn tick(&mut self) {
            self.t += 1;
            if let Some((ch, end)) = self.running
                && self.t >= end
            {
                if self.isr & ISR_EOC != 0 || self.double {
                    self.isr |= ISR_OVR;
                }
                self.isr |= ISR_EOC | ISR_EOS;
                self.dr = 100 + u32::from(ch);
                self.running = None;
            }
        }
    }

    impl AdcRegs for Sim {
        fn isr(&mut self) -> u32 {
            self.tick();
            self.isr
        }
        fn clear_isr(&mut self, bits: u32) {
            self.tick();
            self.isr &= !bits;
        }
        fn cr(&mut self) -> u32 {
            self.tick();
            if self.running.is_some() {
                CR_ADSTART
            } else {
                0
            }
        }
        fn start(&mut self) {
            self.tick();
            let d = if self.delays.is_empty() {
                self.normal
            } else {
                self.delays.remove(0)
            };
            self.running = Some((self.sqr, self.t + d));
        }
        fn stop(&mut self) {
            self.tick();
            if !self.stuck {
                self.running = None;
            }
        }
        fn set_channel(&mut self, ch: u8) {
            self.tick();
            if !self.sqr_broken {
                self.sqr = ch;
            }
        }
        fn channel(&mut self) -> u8 {
            self.tick();
            self.sqr
        }
        fn dr(&mut self) -> u32 {
            self.tick();
            self.isr &= !ISR_EOC;
            self.dr
        }
        fn now(&mut self) -> u32 {
            self.t
        }
    }

    const EOC: u32 = 50;
    const STOP: u32 = 50;

    #[test]
    fn normal_conversions_return_their_own_channel() {
        let (mut s, mut q) = (Sim::new(), Sequencer::new(true, EOC, STOP));
        for ch in [5, 9, 4, 8, 3, 5] {
            assert_eq!(q.convert(&mut s, ch), Ok(100 + u32::from(ch)));
        }
    }

    #[test]
    fn a_timeout_never_shifts_values_to_the_next_channel() {
        let (mut s, mut q) = (Sim::new(), Sequencer::new(true, EOC, STOP));
        // Channel 9's conversion would end long after the wait.
        s.delays = vec![5, 10 * EOC];
        assert_eq!(q.convert(&mut s, 5), Ok(105));
        assert_eq!(q.convert(&mut s, 9), Err(Failure::Timeout));
        // Without the stop it would have ended by now: it must not.
        for _ in 0..(20 * EOC) {
            s.tick();
        }
        assert_eq!(s.isr & ISR_EOC, 0);
        for ch in [4, 8, 3, 5, 9] {
            assert_eq!(q.convert(&mut s, ch), Ok(100 + u32::from(ch)));
        }
        assert!(q.is_ready());
    }

    #[test]
    fn a_stale_eoc_from_before_is_never_taken_for_this_conversion() {
        let (mut s, mut q) = (Sim::new(), Sequencer::new(true, EOC, STOP));
        // Someone left EOC set with channel 5's value in DR.
        s.isr = ISR_EOC | ISR_EOS;
        s.dr = 105;
        assert_eq!(q.convert(&mut s, 9), Ok(109));
    }

    #[test]
    fn a_conversion_still_running_is_stopped_before_the_next() {
        let (mut s, mut q) = (Sim::new(), Sequencer::new(true, EOC, STOP));
        s.sqr = 5;
        s.running = Some((5, 1_000));
        assert_eq!(q.convert(&mut s, 9), Ok(109));
    }

    #[test]
    fn overrun_is_discarded() {
        let (mut s, mut q) = (Sim::new(), Sequencer::new(true, EOC, STOP));
        s.double = true;
        assert_eq!(q.convert(&mut s, 5), Err(Failure::Overrun));
        s.double = false;
        assert_eq!(s.isr & (ISR_EOC | ISR_OVR), 0);
        assert_eq!(q.convert(&mut s, 9), Ok(109));
    }

    #[test]
    fn recovers_after_a_transient() {
        let (mut s, mut q) = (Sim::new(), Sequencer::new(true, EOC, STOP));
        s.delays = vec![10 * EOC; usize::from(MAX_CONSECUTIVE_FAILURES) - 1];
        for _ in 1..MAX_CONSECUTIVE_FAILURES {
            assert_eq!(q.convert(&mut s, 3), Err(Failure::Timeout));
        }
        assert_eq!(q.convert(&mut s, 3), Ok(103));
        assert!(q.is_ready());
    }

    #[test]
    fn persistent_failures_take_it_out_of_service() {
        let (mut s, mut q) = (Sim::new(), Sequencer::new(true, EOC, STOP));
        s.normal = 10 * EOC;
        for _ in 0..MAX_CONSECUTIVE_FAILURES {
            assert_eq!(q.convert(&mut s, 3), Err(Failure::Timeout));
        }
        assert!(!q.is_ready());
        s.normal = 5;
        assert_eq!(q.convert(&mut s, 3), Err(Failure::NotReady));
    }

    #[test]
    fn a_stop_that_does_not_stop_ends_service_at_once() {
        let (mut s, mut q) = (Sim::new(), Sequencer::new(true, EOC, STOP));
        s.stuck = true;
        s.normal = 10 * EOC;
        assert_eq!(q.convert(&mut s, 3), Err(Failure::NotReady));
        assert!(!q.is_ready());
    }

    #[test]
    fn channel_readback_mismatch_converts_nothing() {
        let (mut s, mut q) = (Sim::new(), Sequencer::new(true, EOC, STOP));
        s.sqr_broken = true;
        assert_eq!(q.convert(&mut s, 9), Err(Failure::Channel));
        assert!(s.running.is_none());
    }

    #[test]
    fn wire_value_scales_16_bit_and_refuses_what_does_not_fit() {
        assert_eq!(wire_value(0, 16), Some(0));
        assert_eq!(wire_value(0xFFFF, 16), Some(0x0FFF));
        assert_eq!(wire_value(0x8000, 16), Some(0x0800));
        assert_eq!(wire_value(0x000F, 16), Some(0));
        assert_eq!(wire_value(0x1_0000, 16), None);
        assert_eq!(wire_value(0xFFFF_FFFF, 16), None);
        assert_eq!(wire_value(0x0FFF, 12), Some(0x0FFF));
        assert_eq!(wire_value(0x1000, 12), None);
        assert_eq!(wire_value(1, 0), None);
        assert_eq!(wire_value(1, 17), None);
    }

    #[test]
    fn a_value_wider_than_the_resolution_counts_as_a_failure() {
        let (mut s, mut q) = (Sim::new(), Sequencer::new(true, EOC, STOP));
        // Sim results are 100 + ch: channel 9 at 6 bits does not fit.
        assert_eq!(q.convert_wire(&mut s, 9, 12), Ok(109));
        for _ in 1..MAX_CONSECUTIVE_FAILURES {
            assert_eq!(q.convert_wire(&mut s, 9, 6), Err(Failure::Width));
        }
        assert!(q.is_ready());
        // A good one in between resets the count.
        assert_eq!(q.convert_wire(&mut s, 9, 16), Ok(109 >> 4));
        for _ in 0..MAX_CONSECUTIVE_FAILURES {
            assert_eq!(q.convert_wire(&mut s, 9, 6), Err(Failure::Width));
        }
        assert!(!q.is_ready());
        assert_eq!(q.convert_wire(&mut s, 9, 16), Err(Failure::NotReady));
    }

    #[test]
    fn adc12_enable_keeps_lincalrdyw_and_clears_action_bits() {
        use h7_adc12_cr::*;
        // After calibration: ADVREGEN, BOOST = 10, ADCALLIN, all
        // LINCALRDYWx set.
        let after_cal = (1 << 28) | (0b10 << 8) | (1 << 16) | LINCALRDYW_ALL;
        let on = enable(after_cal);
        assert_eq!(on, after_cal | ADEN);
        assert!(linearity_kept(on));
        // A stray action bit read back is never written as 1.
        assert_eq!(enable(after_cal | (1 << 31) | (1 << 2)) & ACTION_BITS, 0);
        // Any LINCALRDYWx bit read as 0 is kept 0 (no toggle) and fails
        // the check.
        for b in 22..=27 {
            let cr = after_cal & !(1 << b);
            assert_eq!(enable(cr) & LINCALRDYW_ALL, cr & LINCALRDYW_ALL);
            assert!(!linearity_kept(enable(cr)));
        }
        assert!(!linearity_kept(0));
    }

    #[test]
    fn h743_boost_per_revision() {
        use h7_adc12_cr::*;
        // Revision V: the H723's two-bit field.
        assert_eq!(h743_boost(0x2003), Some(BOOST_2BIT_10));
        assert_eq!(BOOST_2BIT_10.bits, 0b10 << 8);
        // Revision Y: bit 8 only, reserved bit 9 never written or checked.
        let y = h743_boost(0x1003).unwrap();
        assert_eq!(y.bits, 1 << 8);
        assert_eq!(y.mask, 1 << 8);
        assert_eq!(y.bits & (1 << 9), 0);
        // Revisions Z and X, and anything else: refused.
        for rev in [0x1001, 0x2001, 0, 0xFFFF, 0x2004] {
            assert_eq!(h743_boost(rev), None);
        }
        // The value always lies inside its mask.
        for b in [BOOST_2BIT_10, y] {
            assert_eq!(b.bits & !b.mask, 0);
        }
    }

    #[test]
    fn not_ready_from_init() {
        let (mut s, mut q) = (Sim::new(), Sequencer::new(false, EOC, STOP));
        assert_eq!(q.convert(&mut s, 3), Err(Failure::NotReady));
    }

    #[test]
    fn failure_streak_takes_the_adc_out_of_service_for_good() {
        let mut f = FailureStreak::new();
        // A success resets the count: transients never add up.
        for _ in 0..3 {
            for _ in 1..MAX_CONSECUTIVE_FAILURES {
                assert!(!f.record(false));
            }
            assert!(f.in_service());
            assert!(!f.record(true));
        }
        for _ in 1..MAX_CONSECUTIVE_FAILURES {
            assert!(!f.record(false));
        }
        // The limit-th failure in a row: reported once, then out for good.
        assert!(f.record(false));
        assert!(!f.in_service());
        assert!(!f.record(false));
        assert!(!f.record(true));
        assert!(!f.in_service());
    }
}
