// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The UART host link's receiver without the hardware (no_std): a USART's
//! receive DMA stream running circular into a static ring, and the reader
//! that takes bytes out of it (`kiseki-fw-stm32/src/uart_link.rs` drives
//! the registers through [`RxPort`]).
//!
//! **What the DMA does** (RM0090 Rev 23, sections 10.3.8, 10.3.14 and
//! 10.3.17 to 10.3.18, pp. 315, 322 and 324 to 326; GD32F4xx User Manual
//! Rev 2.8, sections 10.4.4, 10.4.8, 10.4.9 and 10.5.1, pp. 208, 211 to
//! 212 and 214 to 215): in circular mode the stream writes each received
//! byte at its memory pointer, counts NDTR down and, at zero, reloads it
//! and starts again at the ring's start; it sets the half-transfer flag
//! (HTIF) when NDTR passes half the ring and the transfer-complete flag
//! (TCIF) when it reaches zero. Clearing EN by software also sets TCIF
//! ("to indicate the end of transfer due to the stream interruption").
//! A bus error clears EN and sets TEIF. Re-enabling a stream restarts it
//! from its memory address register, not where it stopped, and every
//! flag of the stream must be clear first.
//!
//! **Where the DMA is.** The stream's interrupt counts each HTIF and TCIF
//! as one half-ring pass ([`RxPort::halves`], wrapping) and clears them;
//! NDTR gives the place inside the ring. Together they give the number of
//! bytes the DMA wrote since the stream started ([`write_count`]), as a
//! wrapping 32-bit count: a pass whose interrupt has not run yet shows as
//! NDTR in the other half than the count says, and is added. That holds
//! while the interrupt runs within half a ring's time of its flag (at
//! 4.5 Mbaud, the fastest the F4 builds, half of the 8 KiB ring is 9 ms;
//! interrupt latency is microseconds). The reader keeps its own count of
//! bytes taken; the difference is what waits.
//!
//! **No byte twice, none out of order.** Both counts only grow, so a byte
//! is delivered at most once and in order. Bytes are copied and then the
//! write count is read again: if the DMA may have overwritten any of them
//! during the copy (the ring overran), the copy is dropped. The reader
//! never reads the USART's data register: the DMA owns it, and a
//! software read between a byte's arrival and the DMA's would take that
//! byte from the ring.
//!
//! **Errors.**
//! * A line error (framing, noise, overrun, parity) is only counted
//!   ([`LineWatch`]): the DMA keeps running and transfers the byte (RM0090
//!   USART, "Framing error": "the data is transferred"), the framing's CRC
//!   drops the one frame it lands in, and the next delimiter
//!   resynchronises. Nothing is stopped, so nothing is restarted or read
//!   again. The flags clear themselves (status register read by
//!   [`RxPort::line_flags`], then the DMA's own data register read).
//! * A ring overrun (the reader fell more than a ring behind): the bytes
//!   overwritten are lost; the reader skips to half a ring behind the DMA
//!   and reports [`Event::Overrun`], and the caller drops its partial
//!   frame and skips to the next delimiter. No byte already delivered is
//!   delivered again (the count only grows).
//! * A stream that stopped (a transfer error, which a static ring in main
//!   SRAM never gives; or a count that does not read consistently): the
//!   reader stops it for good (EN cleared and read back as 0, bounded),
//!   clears all its flags, zeroes the half count, reprograms address and
//!   NDTR and enables it ([`RxPort::start`]), and reports
//!   [`Event::Restarted`]. What the old run left in the ring is never
//!   read: the new run's count starts at 0 with the reader's. The bytes
//!   since the last read are lost with the frame in progress.
//! * A write count behind the reader's (a half-ring pass whose flag
//!   someone cleared without counting it leaves the count a ring short
//!   inside the next flag-to-interrupt window): never taken for an
//!   overrun. The stream is restarted as above ([`Event::Resynced`]), so
//!   the reader never moves back and nothing is delivered twice.

use core::sync::atomic::{AtomicU8, Ordering, fence};

/// The DMA stream and the USART, as the reader sees them.
pub trait RxPort {
    /// Data items the stream has left before the end of the ring
    /// (DMA_SxNDTR; at most the ring's length).
    fn remaining(&self) -> u32;
    /// Half-ring passes the stream's interrupt counted since the last
    /// [`RxPort::start`] (wrapping).
    fn halves(&self) -> u32;
    /// The stream is enabled (EN reads 1).
    fn enabled(&self) -> bool;
    /// Clear EN and wait, bounded, until it reads 0; `false` if it did not.
    fn stop(&mut self) -> bool;
    /// On a stopped stream: clear every flag of the stream, set the half
    /// count to 0, program the ring's start as the memory address and its
    /// length as NDTR (circular, byte wide, memory increment), enable.
    fn start(&mut self);
    /// The USART's line error flags (its status register; never the data
    /// register).
    fn line_flags(&self) -> LineFlags;
}

/// Line error flags of the USART's status register.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineFlags {
    /// FE: a stop bit was not seen (also a break).
    pub framing: bool,
    /// NE: noise on a sample; the byte is still transferred.
    pub noise: bool,
    /// ORE: a byte arrived before the last one was taken (by the DMA).
    pub overrun: bool,
    /// PE: parity (never set: no parity on the link).
    pub parity: bool,
}

impl LineFlags {
    /// Any flag set.
    pub const fn any(&self) -> bool {
        self.framing || self.noise || self.overrun || self.parity
    }
}

/// What a [`RxRing::read`] met besides bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// Nothing.
    None,
    /// The ring overran: `lost` bytes were never delivered. The bytes
    /// delivered next do not continue the ones before (drop the partial
    /// frame and skip to the next delimiter).
    Overrun {
        /// Bytes skipped.
        lost: u32,
    },
    /// The stream had stopped and was started again; the bytes delivered
    /// next are the new run's.
    Restarted,
    /// The write count read behind the reader's (a half-ring pass that
    /// was never counted): the stream was restarted, as for
    /// [`Event::Restarted`]; nothing is delivered twice.
    Resynced,
    /// The stream had stopped and its EN bit did not read 0 within the
    /// bound: nothing reprogrammed (tried again at the next read).
    Stuck,
}

/// One [`RxRing::read`]: `n` bytes copied out, the first being the
/// `start`-th byte of the stream's run, and what else happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Read {
    /// Bytes copied into the buffer.
    pub n: usize,
    /// Count of the first one (the run's byte number, wrapping).
    pub start: u32,
    /// What happened besides.
    pub event: Event,
}

/// Bytes the DMA wrote since the stream started: the half-ring passes the
/// interrupt counted and NDTR, read until the count did not change around
/// NDTR (at most four times). `None`: the count kept changing or NDTR is
/// beyond the ring (the caller restarts the stream).
pub fn write_count<P: RxPort + ?Sized>(port: &P, cap: u32) -> Option<u32> {
    let half = cap / 2;
    for _ in 0..4 {
        let h1 = port.halves();
        let rem = port.remaining();
        let h2 = port.halves();
        if h1 != h2 {
            continue;
        }
        let w = cap.checked_sub(rem)?;
        let second = w >= half;
        let off = if second { w.wrapping_sub(half) } else { w };
        // The count's parity says which half the DMA is in; NDTR in the
        // other half is a pass whose interrupt has not run yet.
        let h = if second == (h1 & 1 == 1) {
            h1
        } else {
            h1.wrapping_add(1)
        };
        return Some(h.wrapping_mul(half).wrapping_add(off));
    }
    None
}

/// `a` is behind `b` in wrapping 32-bit counts.
const fn behind(a: u32, b: u32) -> bool {
    a.wrapping_sub(b) >= 1 << 31
}

/// The reader of a circular DMA receive ring of a power-of-two length.
#[derive(Clone, Debug)]
pub struct RxRing {
    cap: u32,
    read: u32,
    written: u32,
    /// Overruns, bytes lost to them, restarts of the stream.
    pub overruns: u32,
    /// Bytes skipped by overruns.
    pub lost: u32,
    /// Restarts of a stopped stream.
    pub restarts: u32,
    /// Restarts after a write count behind the reader's.
    pub resyncs: u32,
}

impl RxRing {
    /// A reader for a ring of `cap` bytes (a power of two of at least 4
    /// and at most 2^16, NDTR's range; anything else is rounded down to
    /// one).
    pub const fn new(cap: usize) -> Self {
        let cap = if cap > 1 << 16 {
            1 << 16
        } else if cap < 4 {
            4
        } else {
            cap
        };
        // Round down to a power of two (`cap` is 4..=2^16 here).
        let cap = 1u32.wrapping_shl(31u32.wrapping_sub((cap as u32).leading_zeros()));
        Self {
            cap,
            read: 0,
            written: 0,
            overruns: 0,
            lost: 0,
            restarts: 0,
            resyncs: 0,
        }
    }

    /// The ring's length.
    pub const fn capacity(&self) -> u32 {
        self.cap
    }

    /// Bytes taken since the stream's run started (wrapping).
    pub const fn taken(&self) -> u32 {
        self.read
    }

    /// The write count the last read saw (the stream's bytes written in
    /// its run; what [`LineWatch::observe`] compares).
    pub const fn written(&self) -> u32 {
        self.written
    }

    /// Start the stream (stopping it first, bounded): the first run.
    /// `false` if EN did not read 0 (the stream is then left alone; a
    /// later [`RxRing::read`] tries again).
    pub fn begin<P: RxPort + ?Sized>(&mut self, port: &mut P) -> bool {
        if !port.stop() {
            return false;
        }
        port.start();
        self.read = 0;
        self.written = 0;
        true
    }

    /// Stop and start the stream again, dropping what the old run left.
    fn restart<P: RxPort + ?Sized>(&mut self, port: &mut P) -> Read {
        if !self.begin(port) {
            return Read {
                n: 0,
                start: self.read,
                event: Event::Stuck,
            };
        }
        self.restarts = self.restarts.wrapping_add(1);
        Read {
            n: 0,
            start: 0,
            event: Event::Restarted,
        }
    }

    /// A write count behind the reader's: a half-ring pass was not counted
    /// (its flag cleared by someone else), so the count is a ring short and
    /// cannot be trusted. Restart the stream, which zeroes both counts; the
    /// reader never moves back.
    fn resync<P: RxPort + ?Sized>(&mut self, port: &mut P) -> Read {
        let mut r = self.restart(port);
        if r.event == Event::Restarted {
            self.restarts = self.restarts.wrapping_sub(1);
            self.resyncs = self.resyncs.wrapping_add(1);
            r.event = Event::Resynced;
        }
        r
    }

    /// An overrun seen at write count `t` (ahead of the reader by more
    /// than the ring): skip to half a ring behind it.
    fn overrun(&mut self, t: u32) -> Read {
        let keep = self.cap / 2;
        let to = t.wrapping_sub(keep);
        let lost = to.wrapping_sub(self.read);
        self.read = to;
        self.written = t;
        self.overruns = self.overruns.wrapping_add(1);
        self.lost = self.lost.wrapping_add(lost);
        Read {
            n: 0,
            start: to,
            event: Event::Overrun { lost },
        }
    }

    /// Copy what arrived (at most `out.len()` bytes) out of `ring` (the
    /// stream's memory, [`RxRing::capacity`] bytes; a shorter slice is
    /// read as zeros past its end).
    pub fn read<P: RxPort + ?Sized>(
        &mut self,
        port: &mut P,
        ring: &[AtomicU8],
        out: &mut [u8],
    ) -> Read {
        if !port.enabled() {
            return self.restart(port);
        }
        let Some(t) = write_count(port, self.cap) else {
            return self.restart(port);
        };
        let fill = t.wrapping_sub(self.read);
        if behind(t, self.read) {
            return self.resync(port);
        }
        if fill > self.cap {
            return self.overrun(t);
        }
        let start = self.read;
        let n = usize::try_from(fill).unwrap_or(usize::MAX).min(out.len());
        // The ring's bytes after the count that covers them.
        fence(Ordering::Acquire);
        let mask = self.cap.wrapping_sub(1);
        for (i, o) in out.iter_mut().take(n).enumerate() {
            let at = start.wrapping_add(i as u32) & mask;
            *o = ring
                .get(at as usize)
                .map_or(0, |b| b.load(Ordering::Relaxed));
        }
        fence(Ordering::Acquire);
        // Overwritten during the copy? Then none of it counts.
        let Some(t2) = write_count(port, self.cap) else {
            return self.restart(port);
        };
        if behind(t2, t) {
            return self.resync(port);
        }
        self.written = t2;
        if t2.wrapping_sub(start) > self.cap {
            return self.overrun(t2);
        }
        self.read = start.wrapping_add(n as u32);
        Read {
            n,
            start,
            event: Event::None,
        }
    }
}

/// Line errors counted once each: a flag stays set until the status
/// register was read and then the DMA read the next byte, so a flag still
/// set with no byte written since the last look is the same error.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineWatch {
    last: LineFlags,
    at: u32,
    /// Framing errors (breaks included).
    pub framing: u32,
    /// Noise errors (the byte was still taken).
    pub noise: u32,
    /// USART overruns (a byte lost before the DMA took it).
    pub overrun: u32,
    /// Parity errors.
    pub parity: u32,
}

impl LineWatch {
    /// No errors seen.
    pub const fn new() -> Self {
        Self {
            last: LineFlags {
                framing: false,
                noise: false,
                overrun: false,
                parity: false,
            },
            at: 0,
            framing: 0,
            noise: 0,
            overrun: 0,
            parity: 0,
        }
    }

    /// Flags `f`, read before write count `t`: the new errors among them.
    pub fn observe(&mut self, f: LineFlags, t: u32) -> LineFlags {
        let fresh = t != self.at;
        let new = LineFlags {
            framing: f.framing && (fresh || !self.last.framing),
            noise: f.noise && (fresh || !self.last.noise),
            overrun: f.overrun && (fresh || !self.last.overrun),
            parity: f.parity && (fresh || !self.last.parity),
        };
        self.last = f;
        self.at = t;
        let add = |c: &mut u32, b: bool| *c = c.wrapping_add(u32::from(b));
        add(&mut self.framing, new.framing);
        add(&mut self.noise, new.noise);
        add(&mut self.overrun, new.overrun);
        add(&mut self.parity, new.parity);
        new
    }

    /// The counts in the order of `sites::LINE_ERRORS`: overrun, framing,
    /// noise, parity.
    pub const fn counts(&self) -> [u32; 4] {
        [self.overrun, self.framing, self.noise, self.parity]
    }

    /// All errors counted.
    pub const fn total(&self) -> u32 {
        self.framing
            .wrapping_add(self.noise)
            .wrapping_add(self.overrun)
            .wrapping_add(self.parity)
    }

    /// [`LineWatch::observe`] with a write count that may not have read
    /// consistently (`None`, [`write_count`]): taken as bytes written since
    /// the last look (a flag still set then counts again; the stream is
    /// restarted soon after such a read).
    pub fn observe_at(&mut self, f: LineFlags, t: Option<u32>) -> LineFlags {
        let t = t.unwrap_or(self.at.wrapping_add(1));
        self.observe(f, t)
    }

    /// Forget the last look (a restarted stream counts from 0 again).
    pub fn rebase(&mut self) {
        self.last = LineFlags::default();
        self.at = 0;
    }
}

/// What the USART's status register says about the line, for waking the
/// reader: IDLE (an idle line was seen after the last byte and the flag
/// was not cleared since) and ORE.
///
/// The IDLE flag, like the error flags, clears when the status register
/// was read with it set and then the data register is read, which the
/// DMA does for the next byte (RM0090 Rev 23, USART_SR IDLE; GD32F4xx
/// User Manual Rev 3.0, USART_STAT0 IDLEF, p. 533). So after any status
/// read, IDLE set means no byte has arrived since that read: the line is
/// quiet now and every byte received is in the ring. IDLE clear means a
/// byte arrived after an earlier status read and no idle line followed
/// it yet: a frame is in progress (or none came since the receiver
/// started), and an idle line will follow it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineState {
    /// IDLE.
    pub idle: bool,
    /// ORE (with RXNEIE set it raises the interrupt too).
    pub overrun: bool,
}

/// The USART's receive interrupt enables the reader wakes by: RXNEIE
/// (`byte`: the next byte, which the DMA takes at once, still raises the
/// interrupt) and IDLEIE (`idle`: the end of a frame).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WakeEnables {
    /// RXNEIE.
    pub byte: bool,
    /// IDLEIE.
    pub idle: bool,
}

/// The enables to set before the reader sleeps on an empty ring, from the
/// status register as read before the ring (whose read found nothing):
///
/// * IDLE clear: IDLEIE. The frame in progress ends in an idle line, and
///   IDLE is a sticky flag, so an idle line seen before the enable still
///   raises the interrupt.
/// * IDLE set (the line is quiet, the flag waits for the next byte to be
///   cleared): RXNEIE, the next byte. Its interrupt wakes the reader
///   ([`on_line_irq`]), which reads what came and arms again: IDLEIE now,
///   as IDLE is clear while the frame goes on. The byte may have come
///   between the status read and the enable (its interrupt lost): the
///   caller reads the ring once more after arming, before it sleeps.
/// * IDLE and ORE set: nothing (RXNEIE would fire at once on ORE until a
///   byte clears it): the caller's backstop timer.
pub const fn arm(line: LineState) -> WakeEnables {
    if !line.idle {
        WakeEnables {
            byte: false,
            idle: true,
        }
    } else if !line.overrun {
        WakeEnables {
            byte: true,
            idle: false,
        }
    } else {
        WakeEnables {
            byte: false,
            idle: false,
        }
    }
}

/// The USART interrupt with `enabled` set and the status register `line`
/// read in it: the enables to leave and whether to wake the reader.
///
/// * RXNEIE (a byte came, or ORE): off, and the reader woken. The reader
///   arms IDLEIE itself ([`arm`]) once it found the ring empty.
/// * IDLEIE with IDLE set (the frame ended): off, and the reader woken.
///
/// Each enable that fired is turned off here, so the interrupt cannot
/// repeat on a flag that stays set: at most one interrupt per arming.
/// The interrupt never turns an enable on. Embassy's USART handler runs
/// after this one on the same line and, finding IDLEIE and IDLE both set,
/// would turn IDLEIE off and wake only its own wakers; an IDLEIE set here
/// could meet an IDLE that rose between the two handlers' status reads (a
/// motion tick preempting between them) and lose the wake. An IDLEIE the
/// reader set is always seen by this handler first when IDLE raises the
/// interrupt.
pub const fn on_line_irq(enabled: WakeEnables, line: LineState) -> IrqStep {
    let mut e = enabled;
    let mut wake = false;
    if e.byte {
        e.byte = false;
        wake = true;
    }
    if e.idle && line.idle {
        e.idle = false;
        wake = true;
    }
    IrqStep { enables: e, wake }
}

/// What [`on_line_irq`] decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IrqStep {
    /// The enables to leave set.
    pub enables: WakeEnables,
    /// Wake the reader.
    pub wake: bool,
}

#[cfg(test)]
#[path = "uart_rx_tests.rs"]
mod tests;
