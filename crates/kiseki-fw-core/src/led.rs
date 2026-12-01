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
//! chunk. [`LedPort::poll`] hands the latched frame to the driver
//! ([`LedDriver::send`]) when the chain is idle and the reset gap since
//! the last frame has passed; a frame latched meanwhile replaces the one
//! still waiting (latest wins). The board never sees a frame change while
//! it clocks one out: it gets the bytes once, at `send`.

use kiseki_proto::{LED_CHUNK_BYTES, LedInfo, LedWrite, Tick};

/// Chains fw-core handles per device. PROVISIONAL.
pub const MAX_LED_CHAINS: usize = 1;

/// Frame buffer per chain, bytes: 85 RGB LEDs or 64 RGBW LEDs. RAM: two
/// buffers of this size here (staging, latched), plus the board's
/// waveform buffer.
pub const MAX_LED_BYTES: usize = 256;

/// The board's addressable LED output as fw-core sees it: what the link
/// half's HAL offers. Every method has a default (no chain): an image
/// without one is inert, and without [`Leds::LEDS`] it holds no LED
/// state at all (the buffers live in the board's [`LedPort`], which an
/// image without the code does not have).
pub trait Leds {
    /// The image has the LED code at all. `false` (the default) compiles
    /// fw-core's LED requests out: the device answers
    /// [`kiseki_proto::LedInfoEp`] like any unknown key and ignores
    /// [`kiseki_proto::LedWriteTopic`] (flash and RAM on small boards).
    const LEDS: bool = false;
    /// The answer to [`kiseki_proto::LedInfoEp`].
    fn led_info(&mut self) -> LedInfo {
        LedInfo {
            chains: 0,
            max_bytes: 0,
            frames: 0,
            refused: 0,
        }
    }
    /// Apply one [`LedWrite`] (with the hand-over a `show` may start);
    /// `false` = refused. `now` is the device tick.
    fn led_write(&mut self, w: &LedWrite, now: Tick) -> bool {
        let _ = (w, now);
        false
    }
    /// Advance the transmit state; `true` while a frame is on the wire, in
    /// its reset gap or waiting (poll again soon).
    fn led_poll(&mut self, now: Tick) -> bool {
        let _ = now;
        false
    }
}

/// The chain's hardware, below [`LedPort`]. Every method has a default
/// (no chain).
pub trait LedDriver {
    /// Chains this image drives (0 or 1; at most [`MAX_LED_CHAINS`]).
    fn chains(&self) -> u8 {
        0
    }
    /// The chain is still clocking a frame out.
    fn busy(&self) -> bool {
        false
    }
    /// Clock `frame` out (bytes in wire order, most significant bit
    /// first). Called only while not [`LedDriver::busy`] and after the
    /// reset gap; the board copies or encodes the bytes before returning.
    fn send(&mut self, frame: &[u8]) {
        let _ = frame;
    }
    /// Low time the board needs between two frames, device ticks (at
    /// least the LEDs' reset time).
    fn gap_ticks(&self) -> u32 {
        0
    }
}

/// A chain's buffers and transmit state plus its driver: what a board with
/// the LED code holds (in its link half's HAL) and implements [`Leds`]
/// with. Its RAM is 2 x [`MAX_LED_BYTES`] and a few bytes; an image without
/// the LED code does not contain it.
#[derive(Debug)]
pub struct LedPort<D> {
    core: LedCore,
    drv: D,
}

impl<D: LedDriver + Default> Default for LedPort<D> {
    fn default() -> Self {
        Self::new(D::default())
    }
}

impl<D: LedDriver> LedPort<D> {
    /// A port with nothing latched.
    pub const fn new(drv: D) -> Self {
        Self {
            core: LedCore::new(),
            drv,
        }
    }
    /// The driver.
    pub fn drv(&self) -> &D {
        &self.drv
    }
    /// The driver, mutably.
    pub fn drv_mut(&mut self) -> &mut D {
        &mut self.drv
    }
    /// What the device reports ([`kiseki_proto::LedInfoEp`]).
    pub fn info(&self) -> LedInfo {
        self.core.info(&self.drv)
    }
    /// Apply one write; a latched frame is handed over at once when the
    /// chain is idle. `false` = refused (counted, nothing changed).
    pub fn write(&mut self, w: &LedWrite, now: Tick) -> bool {
        let ok = self.core.write(&self.drv, w);
        if ok {
            self.core.poll(&mut self.drv, now);
        }
        ok
    }
    /// Advance the transmit state; see [`Leds::led_poll`].
    pub fn poll(&mut self, now: Tick) -> bool {
        self.core.poll(&mut self.drv, now)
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

/// One chain's buffers and transmit state (inside [`LedPort`]).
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
    const fn new() -> Self {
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
    fn info<D: LedDriver>(&self, hal: &D) -> LedInfo {
        let chains = hal.chains().min(MAX_LED_CHAINS as u8);
        LedInfo {
            chains,
            max_bytes: if chains == 0 { 0 } else { MAX_LED_BYTES as u16 },
            frames: self.frames,
            refused: self.refused,
        }
    }

    /// Apply one write; `false` = refused (counted, nothing changed).
    fn write<D: LedDriver>(&mut self, hal: &D, w: &LedWrite) -> bool {
        let ok = self.try_write(hal, w).is_some();
        if !ok {
            self.refused = self.refused.wrapping_add(1);
        }
        ok
    }

    fn try_write<D: LedDriver>(&mut self, hal: &D, w: &LedWrite) -> Option<()> {
        if w.chain >= hal.chains().min(MAX_LED_CHAINS as u8) {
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
    fn poll<D: LedDriver>(&mut self, hal: &mut D, now: Tick) -> bool {
        if self.phase == Phase::Sending && !hal.busy() {
            self.phase = Phase::Gap(now);
        }
        if let Phase::Gap(t) = self.phase
            && now.wrapping_sub(t) >= hal.gap_ticks()
        {
            self.phase = Phase::Idle;
        }
        if self.phase == Phase::Idle && self.waiting {
            self.waiting = false;
            if let Some(f) = self.latched.get(..usize::from(self.latched_len)) {
                hal.send(f);
                self.phase = Phase::Sending;
            }
        }
        self.phase != Phase::Idle || self.waiting
    }
}
