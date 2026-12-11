// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The STM32F103's line (`fw/kiseki-fw-stm32/src/socket_bus_f1.rs`): one
//! timer, one sample per bit, re-synchronised by the hardware on every
//! falling edge of the line.
//!
//! The F103CB has neither the basic timers nor the second DMA controller
//! the H7 line uses, its free DMA requests all come from TIM1's
//! capture/compare channels at one rate, and its 20 KiB of RAM have no
//! room for an oversampled capture. So the timer runs at the bit rate:
//!
//! * **transmit**: one GPIO BSRR word per bit ([`super::tx_levels`]),
//!   written by DMA at a compare match early in each counter period;
//! * **receive**: the port's input register, read by DMA at a second
//!   compare match half a bit into each period ([`sample_compare`]): one
//!   sample per bit, at its centre;
//! * **re-synchronisation**: the line's pin is TIM1's external trigger
//!   input (ETR); once our transmission is out the timer is put in reset
//!   mode on the inverted ETR, so every falling edge of the reply restarts
//!   the counter and the next sample comes half a bit after it, exactly
//!   what a hardware UART does on its start bit. During our transmission
//!   the reset is off: our own levels come from the same counter, so each
//!   sample is the centre of the level just written.
//!
//! The capture is then a sequence of bit-centre levels, one per bit time,
//! and [`decode`] reads bytes off it: a start sample low, eight data
//! samples, a stop sample high. The checks match the H7 decoder's (every
//! transmitted byte read back unchanged, the reply inside its window,
//! bytes back to back, stop bits high); a corrupted read is an error,
//! never data, with the codec's CRC on top in the firmware.
//!
//! Tolerance: between two falling edges the counter runs free, at most
//! nine and a half bits (a start bit followed by eight data ones and the
//! stop bit), so a sender whose bit time differs from ours by up to about
//! 4.5 % still decodes. A falling edge that comes while the counter is near
//! the sample point drops at most the idle sample before it (the first
//! edge of the reply, whose phase against our counter is arbitrary) or,
//! when it comes just before the sample, has that sample read the start
//! bit twice ([`decode`] skips it); once a frame is under way its edges
//! come near the counter's start and no sample is lost or doubled.

use super::{BYTE_GAP_BITS, LEAD_BITS, RECOVERY_BITS, REPLY_START_BITS, capture_bits};
use kiseki_proto::DriverError;

/// Shortest bit period, in timer ticks, this module accepts: the compare
/// points and the edge filter need room inside a bit.
pub const MIN_BIT_TICKS: u32 = 64;

/// The transmit compare value: the level of period `k` is written one
/// tick after the counter starts it, well before its sample.
pub const TX_COMPARE: u32 = 1;

/// The bit period in ticks of a `clk_hz` timer clock for `baud`, rounded
/// to the nearest tick. `None` when it would not fit the 16-bit counter or
/// is under [`MIN_BIT_TICKS`].
pub const fn bit_ticks(clk_hz: u32, baud: u32) -> Option<u32> {
    if baud == 0 {
        return None;
    }
    let b = baud as u64;
    let Some(bit) = (clk_hz as u64).saturating_add(b / 2).checked_div(b) else {
        return None;
    };
    if bit < MIN_BIT_TICKS as u64 || bit > 65_536 {
        return None;
    }
    Some(bit as u32)
}

/// The receive compare value for a bit period: half a bit into it.
pub const fn sample_compare(bit: u32) -> u32 {
    bit / 2
}

/// Samples (one per bit) the capture takes for `tx_n` bytes sent and
/// `rx_n` expected: the same span as the H7's capture.
pub const fn samples(tx_n: usize, rx_n: usize) -> usize {
    (capture_bits(tx_n, rx_n) as usize).saturating_add(1)
}

/// The capture read in order.
struct Cursor<I: Iterator<Item = bool>> {
    it: I,
}

impl<I: Iterator<Item = bool>> Cursor<I> {
    /// One 8N1 byte whose start sample is among the next `window + 1`
    /// samples; with `double_start`, a second low sample right after the
    /// start is the start bit sampled twice and is skipped. `NoReply`: no
    /// start sample in the window, or the capture ended; `Bus`: the stop
    /// sample low.
    fn byte(&mut self, window: u32, double_start: bool) -> Result<u8, DriverError> {
        let mut idle = 0u32;
        loop {
            if !self.it.next().ok_or(DriverError::NoReply)? {
                break;
            }
            idle = idle.saturating_add(1);
            if idle > window {
                return Err(DriverError::NoReply);
            }
        }
        let mut first = self.it.next().ok_or(DriverError::NoReply)?;
        if double_start && !first {
            first = self.it.next().ok_or(DriverError::NoReply)?;
        }
        let mut b = u8::from(first);
        for k in 1u32..8 {
            if self.it.next().ok_or(DriverError::NoReply)? {
                b |= 1u8.wrapping_shl(k);
            }
        }
        if !self.it.next().ok_or(DriverError::NoReply)? {
            return Err(DriverError::Bus);
        }
        Ok(b)
    }
}

/// Decode one captured transaction from its bit-centre samples (`true` =
/// high, the first at the centre of the first transmitted level).
///
/// First every byte of `tx` must read back unchanged, the first start
/// within [`RECOVERY_BITS`] + 1 + [`LEAD_BITS`] samples, each next one
/// within [`BYTE_GAP_BITS`] of the previous stop sample: any difference or
/// framing fault is `BadEcho`. Then exactly `rx.len()` bytes: the first
/// start within [`REPLY_START_BITS`] samples of our last stop sample, each
/// next within [`BYTE_GAP_BITS`].
///
/// The reply's first falling edge comes at any phase of our counter. When
/// it comes inside the reset's latency before a sample (the edge filter
/// and synchroniser plus the DMA's read, about 1 to 2 % of a bit) that
/// sample already reads the start bit and the restarted counter samples it
/// again. The first reply byte is the TMC2209's sync byte 0x05, whose first
/// data bit is 1, so a second low sample after its start is that double
/// and is skipped. A reply whose first byte starts with a 0 bit is
/// misread, and the codec's sync and CRC checks reject it.
///
/// Errors: `BadEcho`; `NoReply` (no start in a window, or the capture
/// ended first); `Bus` (a reply stop bit low); `Bus` for an empty `tx`.
pub fn decode<I: IntoIterator<Item = bool>>(
    samples: I,
    tx: &[u8],
    rx: &mut [u8],
) -> Result<(), DriverError> {
    if tx.is_empty() {
        return Err(DriverError::Bus);
    }
    let mut c = Cursor {
        it: samples.into_iter(),
    };
    let mut window = RECOVERY_BITS.saturating_add(1).saturating_add(LEAD_BITS);
    for &want in tx {
        match c.byte(window, false) {
            Ok(got) if got == want => {}
            _ => return Err(DriverError::BadEcho),
        }
        window = BYTE_GAP_BITS;
    }
    window = REPLY_START_BITS;
    for (i, slot) in rx.iter_mut().enumerate() {
        *slot = c.byte(window, i == 0)?;
        window = BYTE_GAP_BITS;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
