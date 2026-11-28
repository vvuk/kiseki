// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bring an STM32H7 clock tree back to its reset state (SYSCLK = HSI /
//! 1, every bus prescaler / 1, PLLs and HSE off) from whatever a
//! bootloader left, before the crystal is measured (no_std,
//! host-testable through [`ClockTree`]).
//!
//! The order is chosen so that no step raises the clock above what the
//! flash wait states in force allow:
//!
//! 1. Flash latency to the maximum (more wait states are always safe).
//! 2. HSI on, ready waited for.
//! 3. SYSCLK switched to the HSI, SWS waited for. Leaving a PLL or the
//!    HSE only lowers the core clock (HSI <= 64 MHz).
//! 4. HSIDIV = 1 (64 MHz), HSIDIVF waited for: the core may get faster
//!    here (up to 64 MHz), which step 1 covers.
//! 5. Bus prescalers to / 1 (core <= 64 MHz, every bus limit holds).
//! 6. PLL1, PLL2, PLL3 off, not-ready waited for.
//! 7. HSE off, not-ready waited for (HSEBYP is writable only then).
//!
//! Every wait is bounded by a spin count; a step that does not complete
//! is an `Err` naming it, and the caller refuses to run (outputs already
//! at their safe levels). The HSE is started again by the caller, with
//! HSEBYP = 0, so the bypass setting is always the one written there.
//!
//! The spin count bounds a loop of register reads at an unknown clock;
//! [`SPIN_LIMIT`] is about 2.5 ms at 400 MHz and far longer at 64 MHz,
//! well inside the 500 ms watchdog period either way, and far longer than
//! any of these transitions take (RM0468: a few clock cycles; PLL and
//! HSE stop within microseconds).

/// Polls per wait.
pub const SPIN_LIMIT: u32 = 1_000_000;

/// The steps, in order (for the `Err` and the tests).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Flash latency raised (read back).
    FlashLatency,
    /// HSI on.
    HsiOn,
    /// SYSCLK = HSI.
    SelectHsi,
    /// HSIDIV = 1.
    HsiDiv1,
    /// PLLs off.
    PllsOff,
    /// HSE off.
    HseOff,
}

impl Step {
    /// The refusal message.
    pub const fn message(self) -> &'static str {
        match self {
            Step::FlashLatency => "clock reset: flash latency did not read back",
            Step::HsiOn => "clock reset: the HSI did not become ready",
            Step::SelectHsi => "clock reset: SYSCLK did not switch to the HSI",
            Step::HsiDiv1 => "clock reset: HSIDIV = 1 did not take effect",
            Step::PllsOff => "clock reset: a PLL did not stop",
            Step::HseOff => "clock reset: the HSE did not stop",
        }
    }
}

/// The register operations [`normalise`] needs. Each `do_*` writes, each
/// `*_done` reads the matching status.
pub trait ClockTree {
    /// Write the maximum flash latency; true if it reads back.
    fn max_flash_latency(&mut self) -> bool;
    /// HSION = 1.
    fn hsi_on(&mut self);
    /// HSIRDY.
    fn hsi_ready(&mut self) -> bool;
    /// CFGR.SW = HSI.
    fn select_hsi(&mut self);
    /// CFGR.SWS == HSI.
    fn hsi_selected(&mut self) -> bool;
    /// HSIDIV = 1.
    fn hsi_div1(&mut self);
    /// HSIDIVF (new divider in effect).
    fn hsi_div1_done(&mut self) -> bool;
    /// D1CPRE, HPRE, D1PPRE, D2PPRE1/2, D3PPRE = / 1.
    fn prescalers_div1(&mut self);
    /// PLL1ON = PLL2ON = PLL3ON = 0.
    fn plls_off(&mut self);
    /// No PLLxRDY set.
    fn plls_stopped(&mut self) -> bool;
    /// HSEON = 0.
    fn hse_off(&mut self);
    /// HSERDY clear.
    fn hse_stopped(&mut self) -> bool;
}

fn wait(limit: u32, mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..limit {
        if done() {
            return true;
        }
    }
    done()
}

/// Run the steps in order; stop at the first that does not complete.
pub fn normalise<C: ClockTree>(c: &mut C, limit: u32) -> Result<(), Step> {
    if !c.max_flash_latency() {
        return Err(Step::FlashLatency);
    }
    c.hsi_on();
    if !wait(limit, || c.hsi_ready()) {
        return Err(Step::HsiOn);
    }
    c.select_hsi();
    if !wait(limit, || c.hsi_selected()) {
        return Err(Step::SelectHsi);
    }
    c.hsi_div1();
    if !wait(limit, || c.hsi_div1_done()) {
        return Err(Step::HsiDiv1);
    }
    c.prescalers_div1();
    c.plls_off();
    if !wait(limit, || c.plls_stopped()) {
        return Err(Step::PllsOff);
    }
    c.hse_off();
    if !wait(limit, || c.hse_stopped()) {
        return Err(Step::HseOff);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    /// A clock tree that records the operations and models the hazards:
    /// the core clock must never exceed what the latency allows.
    #[derive(Default)]
    struct Mock {
        log: Vec<&'static str>,
        latency_max: bool,
        latency_sticks: bool,
        on_pll: bool,
        hsi_div: u8,
        hsi_on: bool,
        stuck: Option<Step>,
        pll: bool,
        hse: bool,
    }

    impl Mock {
        fn bootloader() -> Self {
            Mock {
                latency_sticks: true,
                on_pll: true,
                hsi_div: 4,
                hsi_on: false,
                pll: true,
                hse: true,
                ..Default::default()
            }
        }
        /// MHz of the core; the hazard check.
        fn check(&self) {
            let core = if self.on_pll {
                400
            } else {
                64 / u32::from(self.hsi_div)
            };
            // With the bootloader's latency only the bootloader's clock
            // (PLL) or lower is allowed; the HSI at 64 MHz is lower too.
            assert!(core <= 400);
            if !self.on_pll && self.hsi_div == 1 {
                assert!(self.latency_max, "HSI / 1 before the latency was raised");
            }
            if !self.on_pll {
                assert!(self.hsi_on);
            }
        }
        fn stuck(&self, s: Step) -> bool {
            self.stuck == Some(s)
        }
    }

    impl ClockTree for Mock {
        fn max_flash_latency(&mut self) -> bool {
            self.log.push("latency");
            self.latency_max = self.latency_sticks;
            self.latency_max
        }
        fn hsi_on(&mut self) {
            self.log.push("hsi_on");
            if !self.stuck(Step::HsiOn) {
                self.hsi_on = true;
            }
        }
        fn hsi_ready(&mut self) -> bool {
            self.hsi_on
        }
        fn select_hsi(&mut self) {
            self.log.push("select_hsi");
            if !self.stuck(Step::SelectHsi) {
                self.on_pll = false;
            }
            self.check();
        }
        fn hsi_selected(&mut self) -> bool {
            !self.on_pll
        }
        fn hsi_div1(&mut self) {
            self.log.push("hsi_div1");
            if !self.stuck(Step::HsiDiv1) {
                self.hsi_div = 1;
            }
            self.check();
        }
        fn hsi_div1_done(&mut self) -> bool {
            self.hsi_div == 1
        }
        fn prescalers_div1(&mut self) {
            self.log.push("prescalers");
            assert!(!self.on_pll);
        }
        fn plls_off(&mut self) {
            self.log.push("plls_off");
            assert!(!self.on_pll, "PLL stopped while it clocks the core");
            if !self.stuck(Step::PllsOff) {
                self.pll = false;
            }
        }
        fn plls_stopped(&mut self) -> bool {
            !self.pll
        }
        fn hse_off(&mut self) {
            self.log.push("hse_off");
            assert!(!self.pll && !self.on_pll);
            if !self.stuck(Step::HseOff) {
                self.hse = false;
            }
        }
        fn hse_stopped(&mut self) -> bool {
            !self.hse
        }
    }

    #[test]
    fn from_a_bootloader_tree_every_step_in_a_safe_order() {
        let mut m = Mock::bootloader();
        assert_eq!(normalise(&mut m, 10), Ok(()));
        assert_eq!(
            m.log,
            [
                "latency",
                "hsi_on",
                "select_hsi",
                "hsi_div1",
                "prescalers",
                "plls_off",
                "hse_off"
            ]
        );
        assert!(!m.on_pll && m.hsi_div == 1 && !m.pll && !m.hse);
    }

    #[test]
    fn from_the_reset_tree_it_is_a_no_op_that_succeeds() {
        let mut m = Mock {
            latency_sticks: true,
            hsi_div: 1,
            hsi_on: true,
            ..Default::default()
        };
        assert_eq!(normalise(&mut m, 10), Ok(()));
    }

    #[test]
    fn latency_that_does_not_read_back_refuses_before_any_clock_change() {
        let mut m = Mock::bootloader();
        m.latency_sticks = false;
        assert_eq!(normalise(&mut m, 10), Err(Step::FlashLatency));
        assert_eq!(m.log, ["latency"]);
        assert!(m.on_pll);
    }

    #[test]
    fn every_stuck_wait_is_bounded_and_named() {
        for s in [
            Step::HsiOn,
            Step::SelectHsi,
            Step::HsiDiv1,
            Step::PllsOff,
            Step::HseOff,
        ] {
            let mut m = Mock::bootloader();
            m.stuck = Some(s);
            // A stuck HSI cannot be selected: the mock's hazard check
            // would fire, so it is never reached (the step stops first).
            assert_eq!(normalise(&mut m, 100), Err(s));
        }
    }

    #[test]
    fn a_stuck_hsi_never_reaches_the_switch() {
        let mut m = Mock::bootloader();
        m.stuck = Some(Step::HsiOn);
        let _ = normalise(&mut m, 5);
        assert_eq!(m.log, ["latency", "hsi_on"]);
    }

    #[test]
    fn messages_are_distinct() {
        let all = [
            Step::FlashLatency,
            Step::HsiOn,
            Step::SelectHsi,
            Step::HsiDiv1,
            Step::PllsOff,
            Step::HseOff,
        ];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a.message(), b.message());
            }
        }
    }
}
