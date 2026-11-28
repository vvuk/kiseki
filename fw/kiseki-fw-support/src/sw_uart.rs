// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Software single-wire UART for a driver module socket's dedicated line
//! (BTT Octopus: `comm-pin` per socket, the module's PDN_UART).
//!
//! Why software, and why masked: five of the Octopus's eight comm pins have
//! no U(S)ART alternate function on the STM32H723 (`docs/tmc2209.md`
//! "Socket lines"), and a bit-banged UART preempted by the motion tick
//! (SysTick, up to ~40 us = 4.6 bit times at 115200) would put wrong bits on
//! the wire. No baud rate inside the TMC2209's range (>= 9000 baud) keeps a
//! 40 us hole below a quarter bit (that needs <= 6250 baud). So each
//! transmitted byte runs with interrupts masked (one byte = 87 us), and the
//! last byte, the turnaround and the whole reply run in one masked section
//! (bounded by [`REPLY_START_BITS`] and [`BYTE_GAP_BITS`]). Between
//! transmitted bytes the motion tick may run; the gap that leaves (one tick)
//! is far below the 63 bit times that reset the TMC2209's receiver
//! (datasheet Rev. 1.08 p. 18). fw-core runs a socket job only on a quiet
//! device (`Device::socket_quiet`: no stream, stop group or pin toggle) and
//! refuses those while the job runs, so the masked window never delays
//! anything the motion tick times.
//!
//! Timing is absolute from each byte's start edge, from a free-running
//! counter ([`Line::now`], TIM2 at 8 MHz on the firmware): edge `i` of a
//! byte is at `round(i * tick_hz / baud)` ticks, so errors never accumulate
//! within a byte; every byte (sent or received) restarts from its own start
//! edge. Received bits are sampled at their nominal centres measured from
//! the detected start edge.
//!
//! Line states: [`Line::drive`] = push-pull at a level (only for an attached
//! socket, only while transmitting), [`Line::release`] = input with
//! pull-up (idle, and while the module replies). The echo of every
//! transmitted bit is read back at its centre; a line that does not follow
//! (a module driving against us, a short) is `BadEcho`.
//!
//! The device does not retry; the host may (as on the board driver bus).

use kiseki_proto::DriverError;

/// One socket line plus the time base.
pub trait Line {
    /// Free-running counter (wraps), [`Timing::tick_hz`].
    fn now(&self) -> u32;
    /// Drive the line push-pull at `high`.
    fn drive(&mut self, high: bool);
    /// Stop driving: input with pull-up.
    fn release(&mut self);
    /// The line's level.
    fn is_high(&self) -> bool;
    /// Run `f` with interrupts masked.
    fn masked<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R;
}

/// Bit timing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// [`Line::now`] rate.
    pub tick_hz: u32,
    /// Baud rate.
    pub baud: u32,
}

/// Idle (driven high) before a datagram: the datasheet's recovery time
/// after an error, so a failed transaction never spoils the next (p. 18).
pub const RECOVERY_BITS: u32 = 12;

/// How long after our last stop bit the reply's start bit may come. The
/// TMC2209 replies SENDDELAY after the request (SLAVECONF: 0..1 = 8, 2..3 =
/// 3 x 8 bit times, p. 24); the host sets 2 (24 bit times). 40 covers
/// SENDDELAY <= 3 with 16 bit times of margin and bounds the masked window
/// when nothing answers.
pub const REPLY_START_BITS: u32 = 40;

/// Longest pause between reply bytes (from the stop-bit sample to the next
/// start edge). The chip sends the reply's bytes back to back (the next
/// start edge is half a bit after the sample); this bounds a broken reply.
pub const BYTE_GAP_BITS: u32 = 4;

impl Timing {
    /// Ticks from a byte's start edge to `half` half-bit times later,
    /// rounded to the nearest tick.
    pub const fn half_bits(&self, half: u32) -> u32 {
        let baud = if self.baud == 0 { 1 } else { self.baud as u64 };
        // `baud >= 1`, so the divisor is never 0.
        let t = match (half as u64)
            .saturating_mul(self.tick_hz as u64)
            .saturating_add(baud)
            .checked_div(baud.saturating_mul(2))
        {
            Some(t) => t,
            None => u64::MAX,
        };
        if t > u32::MAX as u64 {
            u32::MAX
        } else {
            t as u32
        }
    }

    /// Worst-case masked time of one read transaction's final section, in
    /// ticks: last request byte, the reply window, and an 8-byte reply with
    /// every byte at its longest gap.
    pub const fn masked_read_ticks(&self, reply_len: u32) -> u32 {
        let bits = reply_len
            .saturating_mul(10 + BYTE_GAP_BITS)
            .saturating_add(10 + REPLY_START_BITS);
        self.half_bits(bits.saturating_mul(2))
    }
}

/// Busy-wait until `dt` ticks after `t0`.
fn wait_until<L: Line>(line: &L, t0: u32, dt: u32) {
    while line.now().wrapping_sub(t0) < dt {}
}

/// Transmit one 8N1 byte from now; returns the echo (`None`: start or stop
/// bit read back wrong).
fn send_byte<L: Line>(line: &mut L, t: &Timing, b: u8) -> Option<u8> {
    let t0 = line.now();
    // Start bit (0), data LSB first, stop bit (1).
    let frame: u16 = 0x200 | (u16::from(b) << 1);
    let mut back: u16 = 0;
    for i in 0u32..10 {
        let level = frame.wrapping_shr(i) & 1 != 0;
        wait_until(line, t0, t.half_bits(i.saturating_mul(2)));
        line.drive(level);
        wait_until(line, t0, t.half_bits(i.saturating_mul(2).saturating_add(1)));
        if line.is_high() {
            back |= 1u16.wrapping_shl(i);
        }
    }
    let framing = back & 0x201 == 0x200;
    let echo = (back.wrapping_shr(1) & 0xFF) as u8;
    // End of the stop bit.
    wait_until(line, t0, t.half_bits(20));
    framing.then_some(echo)
}

/// Receive one 8N1 byte whose start edge comes within `window` ticks.
fn recv_byte<L: Line>(line: &mut L, t: &Timing, window: u32) -> Result<u8, DriverError> {
    let w0 = line.now();
    while line.is_high() {
        if line.now().wrapping_sub(w0) > window {
            return Err(DriverError::NoReply);
        }
    }
    let t0 = line.now();
    wait_until(line, t0, t.half_bits(1));
    if line.is_high() {
        // A glitch, not a start bit.
        return Err(DriverError::Bus);
    }
    let mut b = 0u8;
    for k in 0u32..8 {
        wait_until(line, t0, t.half_bits(k.saturating_mul(2).saturating_add(3)));
        if line.is_high() {
            b |= 1u8.wrapping_shl(k);
        }
    }
    wait_until(line, t0, t.half_bits(19));
    if !line.is_high() {
        // Framing error: stop bit low.
        return Err(DriverError::Bus);
    }
    Ok(b)
}

/// One transaction: drive the line idle high for [`RECOVERY_BITS`],
/// transmit `tx` (echo checked), release the line, then receive exactly
/// `rx.len()` bytes (none for a write). The line is released on every
/// return path after transmitting started.
///
/// Errors: `BadEcho` (a transmitted bit read back wrong), `NoReply` (no
/// start bit within the window, or the reply stopped early), `Bus` (a
/// framing error or a glitch start bit), `Bus` for an empty `tx`.
pub fn transact<L: Line>(
    line: &mut L,
    t: &Timing,
    tx: &[u8],
    rx: &mut [u8],
) -> Result<(), DriverError> {
    let Some((last, head)) = tx.split_last() else {
        return Err(DriverError::Bus);
    };
    line.drive(true);
    let idle = line.now();
    wait_until(line, idle, t.half_bits(RECOVERY_BITS.saturating_mul(2)));
    let mut echo_ok = true;
    for &b in head {
        echo_ok &= line.masked(|l| send_byte(l, t, b)) == Some(b);
    }
    line.masked(|l| {
        echo_ok &= send_byte(l, t, *last) == Some(*last);
        l.release();
        if !echo_ok {
            return Err(DriverError::BadEcho);
        }
        let mut window = t.half_bits(REPLY_START_BITS.saturating_mul(2));
        for slot in rx.iter_mut() {
            *slot = recv_byte(l, t, window)?;
            window = t.half_bits(BYTE_GAP_BITS.saturating_mul(2));
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests;
