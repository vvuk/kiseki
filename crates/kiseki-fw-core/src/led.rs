// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Addressable LED chains (WS2812/SK6812 type): the frame buffers and
//! the transmit sequencing, without the hardware.
//!
//! Owned by L (thread mode): nothing here runs in the motion interrupt.
//! The host writes colour bytes into a *staging* buffer in chunks
//! ([`LedWrite`]); a write with `show` copies the staging bytes into the
//! *latched* frame in one step, so a frame is never torn by a later
//! chunk. [`LedCore::poll`] hands the latched frame to the board
//! ([`Leds::led_send`]) when the chain is idle and the reset gap since
//! the last frame has passed; a frame latched meanwhile replaces the one
//! still waiting (latest wins). The board never sees a frame change while
//! it clocks one out: it gets the bytes once, at `led_send`.

use kiseki_proto::{LED_CHUNK_BYTES, LedInfo, LedWrite, Tick};

/// Chains fw-core handles per device. PROVISIONAL.
pub const MAX_LED_CHAINS: usize = 1;

/// Frame buffer per chain, bytes: 85 RGB LEDs or 64 RGBW LEDs. RAM: two
/// buffers of this size here (staging, latched), plus the board's
/// waveform buffer.
pub const MAX_LED_BYTES: usize = 256;

/// The board's addressable LED output. Every method has a default (no
/// chain): an image without one is inert.
pub trait Leds {
    /// The image has the LED code at all. `false` (the default) compiles
    /// fw-core's LED requests out: the device answers
    /// [`kiseki_proto::LedInfoEp`] like any unknown key and ignores
    /// [`kiseki_proto::LedWriteTopic`] (flash on small boards).
    const LEDS: bool = false;
    /// Chains this image drives (0 or 1; at most [`MAX_LED_CHAINS`]).
    fn led_chains(&self) -> u8 {
        0
    }
    /// The chain is still clocking a frame out.
    fn led_busy(&self) -> bool {
        false
    }
    /// Clock `frame` out (bytes in wire order, most significant bit
    /// first). Called only while not [`Leds::led_busy`] and after the
    /// reset gap; the board copies or encodes the bytes before returning.
    fn led_send(&mut self, frame: &[u8]) {
        let _ = frame;
    }
    /// Low time the board needs between two frames, device ticks (at
    /// least the LEDs' reset time).
    fn led_gap_ticks(&self) -> u32 {
        0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Nothing on the wire, gap passed.
    Idle,
    /// The board is clocking a frame out.
    Sending,
    /// The frame ended (seen at this tick); the line rests low.
    Gap(Tick),
}

/// One chain's buffers and transmit state.
#[derive(Debug)]
pub struct LedCore {
    staging: [u8; MAX_LED_BYTES],
    latched: [u8; MAX_LED_BYTES],
    /// Bytes of `latched` that make the frame.
    latched_len: u16,
    /// `latched` holds a frame not yet handed to the board.
    waiting: bool,
    phase: Phase,
    frames: u16,
    refused: u16,
}

impl LedCore {
    pub(crate) const fn new() -> Self {
        Self {
            staging: [0; MAX_LED_BYTES],
            latched: [0; MAX_LED_BYTES],
            latched_len: 0,
            waiting: false,
            phase: Phase::Idle,
            frames: 0,
            refused: 0,
        }
    }

    /// What the device reports ([`kiseki_proto::LedInfoEp`]).
    pub(crate) fn info<H: Leds>(&self, hal: &H) -> LedInfo {
        let chains = hal.led_chains().min(MAX_LED_CHAINS as u8);
        LedInfo {
            chains,
            max_bytes: if chains == 0 { 0 } else { MAX_LED_BYTES as u16 },
            frames: self.frames,
            refused: self.refused,
        }
    }

    /// Apply one write; `false` = refused (counted, nothing changed).
    pub(crate) fn write<H: Leds>(&mut self, hal: &H, w: &LedWrite) -> bool {
        let ok = self.try_write(hal, w).is_some();
        if !ok {
            self.refused = self.refused.wrapping_add(1);
        }
        ok
    }

    fn try_write<H: Leds>(&mut self, hal: &H, w: &LedWrite) -> Option<()> {
        if w.chain >= hal.led_chains().min(MAX_LED_CHAINS as u8) {
            return None;
        }
        let len = usize::from(w.len);
        let src = w.data.get(..len).filter(|_| len <= LED_CHUNK_BYTES)?;
        let start = usize::from(w.offset);
        let end = start.checked_add(len)?;
        // Checked before anything is written: a refused write changes
        // nothing.
        let show = match w.show {
            Some(n) if n == 0 || usize::from(n) > MAX_LED_BYTES => return None,
            s => s,
        };
        self.staging.get_mut(start..end)?.copy_from_slice(src);
        if let Some(n) = show {
            let n_us = usize::from(n);
            let (dst, src) = (self.latched.get_mut(..n_us)?, self.staging.get(..n_us)?);
            dst.copy_from_slice(src);
            self.latched_len = n;
            self.waiting = true;
            self.frames = self.frames.wrapping_add(1);
        }
        Some(())
    }

    /// Advance the transmit state; hands a waiting frame to the board
    /// when the chain is idle. `true` while something is in progress or
    /// waiting (poll again soon).
    pub(crate) fn poll<H: Leds>(&mut self, hal: &mut H, now: Tick) -> bool {
        if self.phase == Phase::Sending && !hal.led_busy() {
            self.phase = Phase::Gap(now);
        }
        if let Phase::Gap(t) = self.phase
            && now.wrapping_sub(t) >= hal.led_gap_ticks()
        {
            self.phase = Phase::Idle;
        }
        if self.phase == Phase::Idle && self.waiting {
            self.waiting = false;
            if let Some(f) = self.latched.get(..usize::from(self.latched_len)) {
                hal.led_send(f);
                self.phase = Phase::Sending;
            }
        }
        self.phase != Phase::Idle || self.waiting
    }
}
