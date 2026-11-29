// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One software-started conversion at a time on an STM32 "ADC v3/v4"
//! style ADC (the H723's ADC3), with every failure discarded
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
        self.failures = 0;
        Ok(v)
    }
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
    fn not_ready_from_init() {
        let (mut s, mut q) = (Sim::new(), Sequencer::new(false, EOC, STOP));
        assert_eq!(q.convert(&mut s, 3), Err(Failure::NotReady));
    }
}
