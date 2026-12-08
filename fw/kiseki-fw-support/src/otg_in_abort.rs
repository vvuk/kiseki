// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Stop the IN transfers a USB bus reset interrupted on a Synopsys OTG
//! core (STM32H723 OTG_HS), so that the endpoints transmit again in the
//! next session (ksk-1kvk; no_std, host-testable through [`OtgIn`]).
//!
//! The fault: an IN endpoint enabled for a transfer (DIEPCTLx.EPENA = 1)
//! when the host resets the bus keeps EPENA set: only the core clears it,
//! on transfer complete or once the endpoint is disabled (RM0468 Rev 3,
//! OTG_DIEPCTLx bit 31, p. 2730), and after a reset the application has to
//! disable each IN endpoint itself ("Transfer Stop Programming for IN
//! endpoints", p. 2807-2808). The USB driver the firmware uses
//! (embassy-usb-synopsys-otg 0.3.3) rewrites DIEPCTLx on a reset without
//! EPDIS, and its `write` waits for EPENA to clear before each packet. So
//! after the re-enumeration the transmit task waits forever: the device
//! takes requests but never answers again (Manta M8P V2.0, two hub resets
//! during driver traffic, 2026-12-06).
//!
//! [`abort_armed`] runs the RM's "IN endpoint disable" sequence (p. 2807)
//! on every IN endpoint, EP 0 included, that still has EPENA set (the
//! RM's "Transfer Stop Programming" after a reset names all DIEPCTLx,
//! p. 2807-2808):
//!
//! 1. SNAK = 1, wait for INEPNE (NAK effective);
//! 2. EPDIS = 1 and SNAK = 1, wait for EPENA to read 0 (the core clears
//!    EPENA and EPDIS as it raises EPDISD);
//! 3. clear INEPNE and EPDISD;
//! 4. wait for GRSTCTL.AHBIDL, flush the endpoint's transmit FIFO
//!    (GRSTCTL.TXFNUM = DIEPCTLx.TXFNUM, TXFFLSH = 1), wait for TXFFLSH
//!    to read 0 (p. 2674: TXFNUM must not change until then).
//!
//! Board code calls it from the USB stack's reset callback (after the
//! driver reconfigured the endpoints, before the host's SetConfiguration
//! enables them again; no control transfer is in progress then: the host
//! waits 10 ms of reset recovery before its first SETUP). EP 0 matters as
//! much as the data endpoints: its control IN uses the same driver `write`,
//! so a status-stage packet the reset interrupted would stop every later
//! control transfer (the device would never enumerate again).
//!
//! Interrupts: the driver's interrupt handler writes GRSTCTL (a TX FIFO 0
//! flush when a SETUP arrives) and clears the DIEPINTx flags of an
//! endpoint it services. Every register write of the sequence therefore
//! runs in an [`OtgIn::critical`] section, and step 4 (AHBIDL wait, flush,
//! TXFFLSH wait) runs in one section, bounded by [`FLUSH_SPIN`] polls per
//! wait. The waits of steps 1 and 2 run with interrupts enabled, bounded by
//! the `spin` argument; a wait that runs out does not stop the sequence (a
//! NAK that is never seen effective, for instance because the handler
//! cleared INEPNE, still gets the disable). The disable is judged by EPENA,
//! not by EPDISD, for the same reason. An endpoint whose EPENA stays set is
//! reported in [`Aborted::stuck`] for the log.

/// Register polls per wait of steps 1 and 2 (interrupts enabled). A poll of
/// an OTG_HS register from the Cortex-M7 at 400 MHz (AHB1 at 200 MHz behind
/// the bus matrix) costs roughly 10 to 100 CPU cycles, so a wait that runs
/// out takes about 0.5 to 5 ms; the core needs a few PHY clocks. The
/// caller runs in thread mode (the USB task), so this delays only other
/// thread-mode tasks, never the motion interrupt; the watchdog (500 ms) is
/// far away. After a reset the NAK may never be reported effective (the
/// RM's reset-time sequence has no NAK step): then the first wait runs out
/// once per armed endpoint, which is harmless.
pub const SPIN_LIMIT: u32 = 20_000;

/// Register polls per wait of step 4, which runs with interrupts masked.
/// The flush takes eight clocks of the slower of the PHY clock (48 MHz) and
/// HCLK: 167 ns (RM0468 Rev 3 p. 2674); 32 polls of at least two AHB
/// cycles (10 ns) each outlast it. Worst case at 100 CPU cycles per poll
/// at 400 MHz: 32 x 0.25 us = 8 us per wait, two waits plus three register
/// accesses: under 17 us masked, once per armed endpoint per bus reset
/// (the driver's own FIFO writes and the FDCAN interrupt body mask longer).
pub const FLUSH_SPIN: u32 = 32;

/// IN endpoints of one OTG core, register by register.
pub trait OtgIn {
    /// IN endpoints of the core, EP 0 included.
    fn endpoints(&self) -> usize;
    /// Run `f` with the USB interrupt (on hardware: every interrupt)
    /// masked.
    fn critical<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T;
    /// DIEPCTLx.EPENA.
    fn armed(&mut self, ep: usize) -> bool;
    /// DIEPCTLx.SNAK = 1.
    fn set_nak(&mut self, ep: usize);
    /// DIEPINTx.INEPNE.
    fn nak_effective(&mut self, ep: usize) -> bool;
    /// DIEPCTLx.EPDIS = 1, SNAK = 1.
    fn disable(&mut self, ep: usize);
    /// Clear DIEPINTx.INEPNE and EPDISD (write 1).
    fn clear_flags(&mut self, ep: usize);
    /// DIEPCTLx.TXFNUM.
    fn fifo(&mut self, ep: usize) -> u8;
    /// GRSTCTL.AHBIDL.
    fn ahb_idle(&mut self) -> bool;
    /// GRSTCTL.TXFNUM = `fifo`, TXFFLSH = 1.
    fn flush(&mut self, fifo: u8);
    /// GRSTCTL.TXFFLSH.
    fn flushing(&mut self) -> bool;
}

/// What [`abort_armed`] found, one bit per IN endpoint.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Aborted {
    /// Endpoints that had EPENA set (a transfer the reset interrupted).
    pub armed: u32,
    /// Of those, the ones whose EPENA still reads 1 afterwards.
    pub stuck: u32,
    /// Of those, the ones whose FIFO flush did not finish within
    /// [`FLUSH_SPIN`] polls.
    pub flush_late: u32,
}

fn wait(spin: u32, mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..spin {
        if done() {
            return true;
        }
    }
    done()
}

/// Disable every IN endpoint, EP 0 included, that still has a transfer
/// enabled and flush its FIFO (module docs). Endpoints at 32 and above are
/// not looked at (an OTG core has at most 16).
pub fn abort_armed<R: OtgIn>(r: &mut R, spin: u32) -> Aborted {
    let mut found = Aborted::default();
    for ep in 0..r.endpoints().min(32) {
        let one = abort_one(r, ep, spin);
        found.armed |= one.armed;
        found.stuck |= one.stuck;
        found.flush_late |= one.flush_late;
    }
    found
}

/// The same sequence for IN endpoint `ep` alone, if it has a transfer
/// enabled: what the CAN bridge runs on its gs_usb IN endpoint at a MODE
/// reset (`docs/can-bridge-proposal.md`, "MODE reset"), so a frame of the
/// closed session that the core already holds is never delivered after
/// the next MODE start. embassy-usb-synopsys-otg 0.3.3 has no per-endpoint
/// IN abort of its own (its only cancel is inside
/// `endpoint_set_enabled(.., false)`, which the USB stack calls at
/// configuration changes, not the application). An endpoint outside the
/// core (or at 32 and above) is left alone. The bits of [`Aborted`] are
/// `1 << ep`.
pub fn abort_one<R: OtgIn>(r: &mut R, ep: usize, spin: u32) -> Aborted {
    let mut found = Aborted::default();
    if ep >= r.endpoints().min(32) || !r.armed(ep) {
        return found;
    }
    let bit = 1u32 << ep;
    found.armed |= bit;
    r.critical(|r| r.set_nak(ep));
    let _ = wait(spin, || r.nak_effective(ep));
    r.critical(|r| r.disable(ep));
    if !wait(spin, || !r.armed(ep)) {
        found.stuck |= bit;
    }
    let flushed = r.critical(|r| {
        r.clear_flags(ep);
        let fifo = r.fifo(ep);
        let _ = wait(FLUSH_SPIN, || r.ahb_idle());
        r.flush(fifo);
        wait(FLUSH_SPIN, || !r.flushing())
    });
    if !flushed {
        found.flush_late |= bit;
    }
    found
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::arithmetic_side_effects)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    /// One IN endpoint of a modelled core: the bits the sequence touches.
    #[derive(Clone, Copy, Default, Debug)]
    struct Ep {
        epena: bool,
        nak: bool,
        /// The core's NAK is in effect (internal state).
        nak_in_effect: bool,
        /// DIEPINTx.INEPNE (a flag the interrupt handler may clear).
        inepne: bool,
        epdis: bool,
        epdisd: bool,
        /// Bytes in its transmit FIFO.
        fifo_bytes: u32,
    }

    /// A model of the OTG core's IN side as RM0468 describes it: SNAK
    /// takes effect after `nak_delay` polls of INEPNE; EPDIS clears EPENA
    /// only once the NAK is in effect (and after `dis_delay` polls of
    /// EPENA); nothing but a disable or a completed transfer clears EPENA.
    /// It records every access with whether interrupts were masked.
    #[derive(Debug)]
    struct Core {
        ep: [Ep; 4],
        nak_delay: u32,
        dis_delay: u32,
        /// A core that never honours the disable.
        deaf: bool,
        /// The driver's interrupt handler clears INEPNE as soon as it is
        /// raised (it clears every flag of an endpoint it services).
        handler_clears_inepne: bool,
        /// A flush that never finishes.
        flush_hangs: bool,
        flushing: u32,
        masked: bool,
        /// Register polls made with interrupts masked.
        masked_polls: u32,
        /// Polls of INEPNE or EPENA made with interrupts masked.
        masked_slow_polls: u32,
        log: Vec<(&'static str, usize, bool)>,
    }

    impl Core {
        fn new() -> Self {
            Self {
                ep: [Ep::default(); 4],
                nak_delay: 3,
                dis_delay: 2,
                deaf: false,
                handler_clears_inepne: false,
                flush_hangs: false,
                flushing: 0,
                masked: false,
                masked_polls: 0,
                masked_slow_polls: 0,
                log: Vec::new(),
            }
        }

        /// A transfer of `bytes` enabled on `ep` (what the driver's
        /// `write` does): data in the FIFO, EPENA = 1.
        fn arm(&mut self, ep: usize, bytes: u32) {
            self.ep[ep].epena = true;
            self.ep[ep].fifo_bytes = bytes;
        }

        /// The bus reset as embassy-usb-synopsys-otg 0.3.3 handles it:
        /// FIFOs flushed, DIEPCTLx rewritten with EPENA written 0, which
        /// does not clear it (RM0468 p. 2730).
        fn bus_reset_as_the_driver_does(&mut self) {
            for e in &mut self.ep {
                e.fifo_bytes = 0;
                e.nak = true;
            }
        }

        /// The driver's `write`: it may start once EPENA reads 0.
        fn write_may_start(&self, ep: usize) -> bool {
            !self.ep[ep].epena
        }

        fn poll(&mut self, slow: bool) {
            if self.masked {
                self.masked_polls += 1;
                if slow {
                    self.masked_slow_polls += 1;
                }
            }
        }

        /// The core's NAK takes effect `nak_delay` polls after SNAK.
        fn advance_nak(&mut self, ep: usize) {
            let e = &mut self.ep[ep];
            if e.nak && !e.nak_in_effect {
                if self.nak_delay == 0 {
                    e.nak_in_effect = true;
                    e.inepne = !self.handler_clears_inepne;
                } else {
                    self.nak_delay -= 1;
                }
            }
        }

        fn names(&self) -> Vec<(&'static str, usize)> {
            self.log.iter().map(|&(n, ep, _)| (n, ep)).collect()
        }
    }

    impl OtgIn for Core {
        fn endpoints(&self) -> usize {
            self.ep.len()
        }
        fn critical<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
            assert!(!self.masked, "critical sections do not nest");
            self.masked = true;
            let v = f(self);
            self.masked = false;
            v
        }
        fn armed(&mut self, ep: usize) -> bool {
            self.poll(true);
            self.advance_nak(ep);
            let e = &mut self.ep[ep];
            if e.epdis && e.nak_in_effect && !self.deaf {
                if self.dis_delay == 0 {
                    e.epena = false;
                    e.epdis = false;
                    e.epdisd = true;
                } else {
                    self.dis_delay -= 1;
                }
            }
            e.epena
        }
        fn set_nak(&mut self, ep: usize) {
            self.log.push(("snak", ep, self.masked));
            self.ep[ep].nak = true;
        }
        fn nak_effective(&mut self, ep: usize) -> bool {
            self.poll(true);
            self.advance_nak(ep);
            self.ep[ep].inepne
        }
        fn disable(&mut self, ep: usize) {
            self.log.push(("epdis", ep, self.masked));
            // EPDIS may be set only with EPENA set (RM0468 p. 2730).
            assert!(self.ep[ep].epena, "EPDIS on an endpoint not enabled");
            self.ep[ep].epdis = true;
            self.ep[ep].nak = true;
        }
        fn clear_flags(&mut self, ep: usize) {
            self.log.push(("clear", ep, self.masked));
            self.ep[ep].inepne = false;
            self.ep[ep].epdisd = false;
        }
        fn fifo(&mut self, ep: usize) -> u8 {
            ep as u8
        }
        fn ahb_idle(&mut self) -> bool {
            self.poll(false);
            true
        }
        fn flush(&mut self, fifo: u8) {
            self.log.push(("flush", usize::from(fifo), self.masked));
            self.ep[usize::from(fifo)].fifo_bytes = 0;
            self.flushing = 2;
        }
        fn flushing(&mut self) -> bool {
            self.poll(false);
            if self.flushing > 0 && !self.flush_hangs {
                self.flushing -= 1;
            }
            self.flushing > 0
        }
    }

    /// The Manta's fault: a reply packet in flight on the bulk IN endpoint
    /// when the hub resets the bus. Without the abort, the next session's
    /// first write never starts; with it, it does.
    #[test]
    fn a_transfer_the_reset_interrupted_no_longer_blocks_the_next_write() {
        let mut core = Core::new();
        core.arm(2, 20);
        core.bus_reset_as_the_driver_does();
        assert!(
            !core.write_may_start(2),
            "without the abort the transmit task waits forever"
        );
        let r = abort_armed(&mut core, SPIN_LIMIT);
        assert_eq!(
            r,
            Aborted {
                armed: 1 << 2,
                ..Aborted::default()
            }
        );
        assert!(core.write_may_start(2));
        assert_eq!(core.ep[2].fifo_bytes, 0);
        assert!(!core.ep[2].inepne && !core.ep[2].epdisd, "flags cleared");
        assert_eq!(
            core.names(),
            [("snak", 2), ("epdis", 2), ("clear", 2), ("flush", 2)],
            "the RM's order: NAK, disable, flags, FIFO flush"
        );
    }

    /// The state read over SWD from the deaf Manta (2026-12-06, unfixed
    /// image): DIEPCTL2 EPENA = 1 with NAKSTS = 1 and INEPNE already
    /// raised, a pending zero-length packet (nothing in the FIFO).
    #[test]
    fn the_captured_state_is_cleared() {
        let mut core = Core::new();
        core.arm(2, 0);
        core.ep[2].nak = true;
        core.ep[2].nak_in_effect = true;
        core.ep[2].inepne = true;
        core.nak_delay = 0;
        let r = abort_armed(&mut core, SPIN_LIMIT);
        assert_eq!(r.armed, 1 << 2);
        assert_eq!(r.stuck, 0);
        assert!(core.write_may_start(2));
    }

    /// A control IN packet (a status stage) the reset interrupted on EP 0:
    /// stopped too, and FIFO 0 flushed, or every later control transfer
    /// would wait for it.
    #[test]
    fn ep0_is_stopped_like_the_others() {
        let mut core = Core::new();
        core.arm(0, 0);
        core.bus_reset_as_the_driver_does();
        let r = abort_armed(&mut core, SPIN_LIMIT);
        assert_eq!(r.armed, 1);
        assert_eq!(r.stuck, 0);
        assert!(core.write_may_start(0));
        assert_eq!(
            core.names(),
            [("snak", 0), ("epdis", 0), ("clear", 0), ("flush", 0)]
        );
    }

    /// Idle endpoints are not touched (a reset with nothing in flight,
    /// every first enumeration).
    #[test]
    fn idle_endpoints_are_left_alone() {
        let mut core = Core::new();
        let r = abort_armed(&mut core, SPIN_LIMIT);
        assert_eq!(r, Aborted::default());
        assert!(core.log.is_empty());
    }

    /// The CAN bridge's MODE reset: only its own IN endpoint is stopped
    /// (here EP 1 while EP 3, the CDC data endpoint, has a transfer in
    /// flight that must go on); an idle or absent endpoint is left alone.
    #[test]
    fn one_endpoint_alone_is_stopped() {
        let mut core = Core::new();
        core.arm(1, 24);
        core.arm(3, 64);
        let r = abort_one(&mut core, 1, SPIN_LIMIT);
        assert_eq!(r.armed, 1 << 1);
        assert_eq!((r.stuck, r.flush_late), (0, 0));
        assert!(core.write_may_start(1));
        assert!(
            !core.write_may_start(3),
            "the other endpoint keeps its transfer"
        );
        assert_eq!(core.ep[3].fifo_bytes, 64);
        assert!(core.names().iter().all(|&(_, ep)| ep == 1));
        // Idle now: nothing to do, nothing written.
        core.log.clear();
        assert_eq!(abort_one(&mut core, 1, SPIN_LIMIT), Aborted::default());
        assert!(core.log.is_empty());
        // Outside the core.
        assert_eq!(abort_one(&mut core, 4, SPIN_LIMIT), Aborted::default());
        assert_eq!(abort_one(&mut core, 40, SPIN_LIMIT), Aborted::default());
        assert!(core.log.is_empty());
    }

    /// Several endpoints in flight: each is stopped.
    #[test]
    fn every_armed_endpoint_is_stopped() {
        let mut core = Core::new();
        core.arm(1, 10);
        core.arm(3, 64);
        let r = abort_armed(&mut core, SPIN_LIMIT);
        assert_eq!(r.armed, 0b1010);
        assert_eq!(r.stuck, 0);
        assert!(core.write_may_start(1) && core.write_may_start(3));
    }

    /// Every register write runs with interrupts masked, the flush with
    /// its waits in one section; the NAK and disable waits run with
    /// interrupts enabled, so the masked polls are bounded by
    /// `FLUSH_SPIN` whatever `spin` is.
    #[test]
    fn writes_and_the_flush_are_masked_the_slow_waits_are_not() {
        let mut core = Core::new();
        core.nak_delay = 500;
        core.arm(1, 10);
        core.arm(2, 20);
        let _ = abort_armed(&mut core, SPIN_LIMIT);
        assert!(
            core.log.iter().all(|&(_, _, masked)| masked),
            "{:?}",
            core.log
        );
        assert_eq!(core.masked_slow_polls, 0);
        assert!(core.masked_polls <= 2 * 2 * (FLUSH_SPIN + 1));
        assert!(!core.masked);
    }

    /// A flush that never finishes: the masked wait ends after
    /// `FLUSH_SPIN` polls and the endpoint is reported.
    #[test]
    fn a_flush_that_does_not_finish_ends_the_masked_wait() {
        let mut core = Core::new();
        core.flush_hangs = true;
        core.arm(2, 20);
        let r = abort_armed(&mut core, SPIN_LIMIT);
        assert_eq!(r.flush_late, 1 << 2);
        assert_eq!(r.stuck, 0);
        assert!(core.masked_polls <= 2 * (FLUSH_SPIN + 1));
    }

    /// The interrupt handler clears INEPNE before the sequence sees it:
    /// the NAK wait runs out, the disable still goes ahead and works.
    #[test]
    fn a_nak_flag_the_handler_cleared_still_gets_the_disable() {
        let mut core = Core::new();
        core.handler_clears_inepne = true;
        core.arm(2, 20);
        let r = abort_armed(&mut core, 100);
        assert_eq!(r.armed, 1 << 2);
        assert_eq!(r.stuck, 0);
        assert!(core.write_may_start(2));
    }

    /// A core that never honours the disable: bounded waits, the endpoint
    /// reported stuck, the FIFO still flushed.
    #[test]
    fn a_core_that_does_not_disable_is_reported_and_the_waits_end() {
        let mut core = Core::new();
        core.deaf = true;
        core.nak_delay = u32::MAX;
        core.arm(2, 20);
        let r = abort_armed(&mut core, 100);
        assert_eq!(r.armed, 1 << 2);
        assert_eq!(r.stuck, 1 << 2);
        assert_eq!(core.names().last(), Some(&("flush", 2)));
    }
}
