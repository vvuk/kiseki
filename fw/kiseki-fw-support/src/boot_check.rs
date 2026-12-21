// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Boot checks (clocks, the device tick's timer clock, supplies): what a
//! failure means for the boot (no_std, host-testable).
//!
//! A failed check never stops the boot (user requirement 2026-11-28: the
//! link must always come up so the board can be identified, report its
//! fault and be sent to its bootloader without a debug probe). The
//! device is locked out instead (`FaultCode::BootCheck`, detail
//! [`Fail::detail`]), and the link is started whenever it can run
//! ([`Fail::link_ok`]). The first failure is the one latched; every
//! failure is logged.

use kiseki_proto::boot_check as cause;

/// One failed check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fail {
    /// `kiseki_proto::boot_check` cause.
    pub cause: u8,
    /// Cause-specific value (see the cause).
    pub value: u32,
    /// For the log.
    pub why: &'static str,
}

impl Fail {
    /// A failure.
    pub const fn new(cause: u8, value: u32, why: &'static str) -> Self {
        Self { cause, value, why }
    }

    /// The fault's `detail`.
    pub const fn detail(&self) -> u32 {
        cause::detail(self.cause, self.value)
    }

    /// Whether the link can run after this failure. Every clock failure
    /// leaves a valid link clock: USB runs from HSI48 trimmed by the CRS
    /// (no crystal involved), the crystal-free fallback tree keeps that,
    /// and CAN takes the crystal on the G0, which no G0 check fails, and
    /// APB1 on the F103 and F4, which the fallback tree clocks. Only a
    /// missing USB transceiver supply leaves no link.
    pub const fn link_ok(&self) -> bool {
        self.cause != cause::USB_SUPPLY
    }
}

/// The device tick timer's clock `hz` against the build's `expected`.
pub const fn tick_clock(hz: u32, expected: u32) -> Result<(), Fail> {
    if hz == expected {
        Ok(())
    } else {
        Err(Fail::new(
            cause::TICK_CLOCK,
            hz / 1000,
            "TIM2 clock differs from the chip's TIM2_CLOCK_HZ: device tick rate wrong",
        ))
    }
}

/// A timer's prescaler as read back after init (`read`) against the value
/// its setup wrote (`expected`), the timer counting `timer_hz`. A
/// prescaler that did not take (the GD32F425 defines only word access to
/// its timer registers, and the HAL writes PSC as a halfword) makes the
/// tick rate wrong as surely as a wrong clock, so it locks out with the
/// same cause; the value is then the rate the read prescaler counts at,
/// in kHz.
pub const fn tick_prescaler(
    read: u16,
    expected: u16,
    timer_hz: u32,
    why: &'static str,
) -> Result<(), Fail> {
    if read == expected {
        Ok(())
    } else {
        let hz = match timer_hz.checked_div((read as u32).saturating_add(1)) {
            Some(hz) => hz,
            None => 0,
        };
        Err(Fail::new(cause::TICK_CLOCK, hz / 1000, why))
    }
}

/// The boot's outcome from every check, in boot order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// The fault to latch (the first failure), if any.
    pub lock_out: Option<Fail>,
    /// Start the link.
    pub link: bool,
}

/// Combine the checks' results (boot order).
pub fn decide(checks: &[Result<(), Fail>]) -> Outcome {
    let mut lock_out = None;
    let mut link = true;
    for f in checks.iter().filter_map(|r| r.err()) {
        if lock_out.is_none() {
            lock_out = Some(f);
        }
        link &= f.link_ok();
    }
    Outcome { lock_out, link }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(c: u8) -> Result<(), Fail> {
        Err(Fail::new(c, 7, "x"))
    }

    #[test]
    fn all_pass() {
        assert_eq!(
            decide(&[Ok(()), Ok(()), Ok(())]),
            Outcome {
                lock_out: None,
                link: true
            }
        );
    }

    #[test]
    fn each_cause_locks_out_and_keeps_the_link_but_the_usb_supply() {
        for c in 1..=8u8 {
            let o = decide(&[Ok(()), f(c), Ok(())]);
            assert_eq!(o.lock_out.map(|x| x.cause), Some(c));
            assert_eq!(o.link, c != cause::USB_SUPPLY, "cause {c}");
            assert_eq!(o.lock_out.unwrap().detail(), cause::detail(c, 7));
        }
    }

    #[test]
    fn first_failure_latched_any_linkless_failure_drops_the_link() {
        let o = decide(&[
            f(cause::CRYSTAL_BEFORE),
            f(cause::TICK_CLOCK),
            f(cause::USB_SUPPLY),
        ]);
        assert_eq!(o.lock_out.unwrap().cause, cause::CRYSTAL_BEFORE);
        assert!(!o.link);
    }

    #[test]
    fn tick_clock_check() {
        assert!(tick_clock(200_000_000, 200_000_000).is_ok());
        let e = tick_clock(64_000_000, 200_000_000).unwrap_err();
        assert_eq!(e.detail(), cause::detail(cause::TICK_CLOCK, 64_000));
    }

    #[test]
    fn tick_prescaler_check() {
        // The F4's TIM2: 72 MHz, PSC 8 -> 8 MHz.
        assert!(tick_prescaler(8, 8, 72_000_000, "x").is_ok());
        // A dropped write leaves PSC 0: counting at 72 MHz.
        let e = tick_prescaler(0, 8, 72_000_000, "x").unwrap_err();
        assert_eq!(e.cause, cause::TICK_CLOCK);
        assert_eq!(e.detail(), cause::detail(cause::TICK_CLOCK, 72_000));
        assert!(e.link_ok());
        // Any other value, the largest included, fails without overflow.
        let e = tick_prescaler(u16::MAX, 71, 72_000_000, "x").unwrap_err();
        assert_eq!(e.value, 72_000_000 / 65_536 / 1000);
    }
}
