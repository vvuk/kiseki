// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The STM32F103 single-wire driver bus held high between datagrams
//! (board `uart-bus ... { mode "single-wire"; idle "driven" }`;
//! `kiseki-fw-stm32` `driver_bus.rs`, `F1HalfDuplex`): when a read's
//! request releases the line, when the receiver starts, when a late start
//! fails the read, and when the line is driven again. Times are in
//! microseconds of the firmware's 1 MHz clock (embassy-time).
//!
//! The margins are the STM32F4 driven lines' ([`crate::sw_uart`]
//! [`HOLD_BITS`], [`RELEASE_LIMIT_BITS`], [`REDRIVE_BITS`]). Every bound is
//! taken on the safe side of the two instants the firmware can read: the
//! datagram was queued at `queued` (its first start bit cannot begin
//! earlier, so the end of its last stop bit is no earlier than
//! [`ReadTiming::stop_end_earliest`]), and the transmission was seen
//! complete (TC) at `tc_seen`. The clock truncates, so a reading `r` is a
//! true time in `[r, r + 1)` us: the stop bit ended before `tc_seen + 1`,
//! and the waits measured from `tc_seen` add that microsecond
//! ([`CLOCK_US`]). So a wait from `tc_seen` is never short, and a limit
//! measured from `stop_end_earliest` (a reading taken before the
//! transmission started, so no later than it) is never late.

use crate::sw_uart::{HOLD_BITS, REDRIVE_BITS, RELEASE_LIMIT_BITS};

/// The clock's resolution in microseconds: added to the waits measured
/// from a reading taken after the event they follow.
pub const CLOCK_US: u64 = 1;

/// Bits of one byte on the line (8N1: start, 8 data, stop).
pub const BITS_PER_BYTE: u32 = 10;

/// `bits` bit times at `baud` in microseconds, rounded down.
pub const fn bits_us_down(bits: u32, baud: u32) -> u64 {
    if baud == 0 {
        return 0;
    }
    (bits as u64 * 1_000_000) / baud as u64
}

/// `bits` bit times at `baud` in microseconds, rounded up.
pub const fn bits_us_up(bits: u32, baud: u32) -> u64 {
    if baud == 0 {
        return 0;
    }
    (bits as u64 * 1_000_000).div_ceil(baud as u64)
}

/// The timing of one read request on a driven line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadTiming {
    /// The earliest end of our last stop bit: `queued` plus the request's
    /// bits, rounded down.
    pub stop_end_earliest: u64,
    /// When the transmission was seen complete (TC); the stop bit ended no
    /// later.
    pub tc_seen: u64,
    baud: u32,
}

impl ReadTiming {
    /// A request of `bytes` bytes queued at `queued` and seen complete at
    /// `tc_seen`, on a bus of `baud`.
    pub const fn new(queued: u64, bytes: u32, tc_seen: u64, baud: u32) -> Self {
        Self {
            stop_end_earliest: queued
                .saturating_add(bits_us_down(bytes.saturating_mul(BITS_PER_BYTE), baud)),
            tc_seen,
            baud,
        }
    }

    /// When the line may be released: [`HOLD_BITS`] after TC was seen
    /// (plus [`CLOCK_US`]), so our high covers the whole last stop bit and
    /// one bit time more.
    pub const fn release_at(&self) -> u64 {
        self.tc_seen
            .saturating_add(CLOCK_US)
            .saturating_add(bits_us_up(HOLD_BITS, self.baud))
    }

    /// After the release, how long the firmware waits for the line to fall
    /// before it starts the receiver anyway (a line that does not fall: no
    /// pull-down, or the module already driving it high): one bit time.
    pub const fn settle_by(&self, released: u64) -> u64 {
        released.saturating_add(bits_us_up(1, self.baud))
    }

    /// The latest time the receiver may start and the read still stand:
    /// [`RELEASE_LIMIT_BITS`] after the earliest end of our stop bit, 2 bit
    /// times before the module's earliest reply (SENDDELAY 8 bit times).
    pub const fn receive_limit(&self) -> u64 {
        self.stop_end_earliest
            .saturating_add(bits_us_down(RELEASE_LIMIT_BITS, self.baud))
    }

    /// The receiver started at `rx_on` (after the release) too late: the
    /// read fails (`Bus`), since the module may have met the line still
    /// driven, or started its reply before the receiver.
    pub const fn late(&self, rx_on: u64) -> bool {
        rx_on > self.receive_limit()
    }

    /// When the line may be driven again after a read that did not end
    /// with a whole, valid reply: [`REDRIVE_BITS`] after TC was seen (the
    /// longest SENDDELAY, an 8-byte reply and the module's switch-off;
    /// plus [`CLOCK_US`]).
    pub const fn redrive_at(&self) -> u64 {
        self.tc_seen
            .saturating_add(CLOCK_US)
            .saturating_add(bits_us_up(REDRIVE_BITS, self.baud))
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use kiseki_fw_core::tmc_uart;
    use std::vec::Vec;

    const BAUD: u32 = 115_200;

    /// The figures at 115 200 baud (a bit time is 8.68 us).
    #[test]
    fn figures() {
        let t = ReadTiming::new(1_000, 4, 1_352, BAUD);
        // 40 bits = 347.2 us.
        assert_eq!(t.stop_end_earliest, 1_347);
        assert_eq!(t.release_at(), 1_352 + 1 + 9);
        assert_eq!(t.settle_by(1_362), 1_371);
        // 6 bit times = 52.08 us.
        assert_eq!(t.receive_limit(), 1_347 + 52);
        assert!(!t.late(1_399));
        assert!(t.late(1_400));
        // 208 bit times = 1805.6 us.
        assert_eq!(t.redrive_at(), 1_352 + 1 + 1_806);
        // A release nominally a few us after TC, plus the hold, plus the
        // settle: well inside the limit.
        assert!(!t.late(t.settle_by(t.release_at())));
    }

    /// Whatever the true end of the stop bit, from the nominal end after
    /// the queueing up to the truncated `tc_seen` reading plus one clock
    /// tick (exclusive): the release comes at least `HOLD_BITS` after it, the
    /// re-drive at least `REDRIVE_BITS` after it, and a receiver start
    /// that is not late is at most `RELEASE_LIMIT_BITS` after it.
    #[test]
    fn bounds_hold_for_any_true_stop_end() {
        let bit = 1_000_000.0 / f64::from(BAUD);
        for queued in [0u64, 7, 1_000_003] {
            for delay in [0u64, 1, 5, 40, 90] {
                let nominal = queued as f64 + 40.0 * bit;
                let tc_seen = nominal.ceil() as u64 + delay;
                let t = ReadTiming::new(queued, 4, tc_seen, BAUD);
                // The true end lies in [nominal, tc_seen + 1).
                let mut end = nominal;
                while end < (tc_seen + CLOCK_US) as f64 {
                    assert!(t.release_at() as f64 >= end + f64::from(HOLD_BITS) * bit);
                    assert!(t.redrive_at() as f64 >= end + f64::from(REDRIVE_BITS) * bit);
                    let limit = t.receive_limit();
                    assert!(limit as f64 <= end + f64::from(RELEASE_LIMIT_BITS) * bit);
                    end += 0.37;
                }
            }
        }
        // The module's last drive after the longest SENDDELAY ends before
        // the re-drive: 120 + 80 + 4 bit times.
        const { assert!(REDRIVE_BITS > 120 + 80 + 4) };
        // And the limit leaves the earliest reply (8 bit times) alone.
        const { assert!(RELEASE_LIMIT_BITS + 2 <= 8) };
    }

    /// The STM32F103 USART receiver as RM0008 Rev 21 section 27.3.3
    /// (p. 794) describes it, at 16 samples per bit: in idle it waits for
    /// a falling edge after three 1 samples; the start bit stands if the
    /// 3rd/5th/7th and 8th/9th/10th samples after the edge are mostly 0;
    /// data and stop bits are taken by the majority of samples 8, 9, 10
    /// of each bit; a 0 stop bit is a framing error (the byte is stored
    /// all the same, as the embassy buffered driver does). The receiver
    /// sees nothing before `on` (CR1.RE set).
    fn receive(line: &[bool], on: usize) -> Vec<(u8, bool)> {
        let s = |i: usize| line.get(i).copied().unwrap_or(true);
        let maj = |a: usize| u8::from(s(a)) + u8::from(s(a + 1)) + u8::from(s(a + 2)) >= 2;
        let mut out = Vec::new();
        let mut ones = 0u32;
        let mut i = on;
        while i < line.len() {
            if s(i) {
                ones += 1;
                i += 1;
                continue;
            }
            if ones < 3 {
                ones = 0;
                i += 1;
                continue;
            }
            // Falling edge at sample i (sample 4 of Figure 283).
            let e = i;
            let lows1 = [2, 4, 6].iter().filter(|&&k| !s(e + k)).count();
            let lows2 = [7, 8, 9].iter().filter(|&&k| !s(e + k)).count();
            if lows1 < 2 || lows2 < 2 {
                ones = 0;
                i += 1;
                continue;
            }
            let mut byte = 0u8;
            for b in 0..8 {
                if maj(e + 16 * (b + 1) + 7) {
                    byte |= 1 << b;
                }
            }
            let stop = maj(e + 16 * 9 + 7);
            out.push((byte, !stop));
            // Idle again after the stop bit's samples.
            i = e + 16 * 9 + 10;
            ones = 0;
        }
        out
    }

    const SPB: usize = 16;

    /// The line after our release at sample 0, with the board pulling it
    /// down: low until the module drives it high at `high` samples, its
    /// reply (`reply`) from `start` samples, then high for 4 bit times and
    /// low again (the module's switch-off).
    fn line(high: usize, start: usize, reply: &[u8]) -> Vec<bool> {
        let mut l = std::vec![false; start];
        for x in l.iter_mut().skip(high) {
            *x = true;
        }
        for &b in reply {
            let bits = core::iter::once(false)
                .chain((0..8).map(|k| b & (1 << k) != 0))
                .chain(core::iter::once(true));
            for bit in bits {
                l.extend(core::iter::repeat_n(bit, SPB));
            }
        }
        l.extend(core::iter::repeat_n(true, 4 * SPB));
        l.extend(core::iter::repeat_n(false, 40 * SPB));
        l
    }

    /// The first 8 bytes received, parsed as the reply to `reg`.
    fn parsed(rx: &[(u8, bool)], reg: u8) -> Option<Result<u32, kiseki_proto::DriverError>> {
        let b: Vec<u8> = rx.iter().map(|x| x.0).collect();
        let r: [u8; tmc_uart::REPLY_LEN] = b.get(..tmc_uart::REPLY_LEN)?.try_into().ok()?;
        Some(tmc_uart::parse_reply(reg, &r))
    }

    /// The receiver started on the fallen line, before the module drives
    /// it high: the reply is framed from its start bit and decodes, with
    /// no byte before it (the fall at the release made none, the receiver
    /// being off then). Over every start time and every high lead of at
    /// least the three samples the start detection needs.
    #[test]
    fn receiver_started_on_the_low_line_frames_the_reply() {
        let (reg, value) = (0x06, 0x2100_0040);
        let reply = tmc_uart::build_reply(reg, value);
        for start_bits in [8usize, 24] {
            let start = start_bits * SPB;
            for lead in 3..=start - 2 * SPB {
                let l = line(start - lead, start, &reply);
                for on in (1..start - lead).step_by(3) {
                    let rx = receive(&l, on);
                    assert_eq!(parsed(&rx, reg), Some(Ok(value)), "lead {lead} on {on}");
                    assert!(rx.iter().take(8).all(|x| !x.1), "lead {lead} on {on}");
                }
            }
        }
    }

    /// The receiver left on through the release (the line falls at sample
    /// 0 after our high): the fall is a start bit, a byte of zeros then
    /// ones comes first and the reply is shifted or misframed.
    /// That is why the firmware stops the receiver over the release. And
    /// whatever the receiver gets, from any start time and any lead: the
    /// first eight bytes never parse as a reply with another value.
    #[test]
    fn receiver_on_at_the_fall_or_late_never_gives_wrong_data() {
        let (reg, value) = (0x6F, 0xC00A_0000);
        let reply = tmc_uart::build_reply(reg, value);
        let start = 8 * SPB;
        // On through the release: our high before sample 0.
        let mut l = std::vec![true; 4 * SPB];
        l.extend(line(start - SPB, start, &reply));
        let rx = receive(&l, 0);
        assert_ne!(rx.first().map(|x| x.0), Some(reply[0]), "{rx:x?}");
        assert_ne!(parsed(&rx, reg), Some(Ok(value)));
        // Every start time, including late ones inside the reply.
        for lead in [3usize, 8, 16, 40] {
            let l = line(start - lead, start, &reply);
            for on in 0..l.len() {
                let rx = receive(&l, on);
                if let Some(Ok(v)) = parsed(&rx, reg) {
                    assert_eq!(v, value, "lead {lead} on {on}");
                }
            }
        }
    }
}
