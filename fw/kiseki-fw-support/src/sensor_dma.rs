// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! DMA channels shared by two sensor tasks (K-553; user decision
//! 2026-12-09): on the Sovol Zero toolhead's STM32F103 the eddy probe's
//! I2C2 and the accelerometer's SPI2 have their DMA requests fixed on the
//! same two channels, DMA1 channels 4 and 5 (RM0008 Rev 21, Table 78,
//! p. 282). One sensor at a time.
//!
//! fw-core decides who may hold the channels and refuses the other's
//! activation with an error naming the holder
//! (`kiseki_fw_core::EddyProbes::shares_dma_with_accel`). This module is
//! the physical side: the channels (the chip crate's peripheral tokens,
//! `T`) live in one [`DmaShare`]; a task takes them before it builds its
//! bus driver and gives them back once the driver is dropped
//! ([`Claim`]). A task that finds them taken waits and tries again (only
//! ever for the transfer the other task is finishing: fw-core lets one
//! sensor be active at a time), never preempts.
//!
//! Single executor: both tasks run in one future (`join`), so a `Cell`
//! does; nothing here is `Sync`.

use core::cell::Cell;

/// The sensors that share the channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Sensor {
    /// The eddy probe's I2C bus.
    EddyProbe,
    /// The accelerometer's SPI bus.
    Accel,
}

/// The shared channels and who holds them.
pub struct DmaShare<T> {
    slot: Cell<Option<T>>,
    holder: Cell<Option<Sensor>>,
}

impl<T> DmaShare<T> {
    /// The channels, free.
    pub const fn new(channels: T) -> Self {
        Self {
            slot: Cell::new(Some(channels)),
            holder: Cell::new(None),
        }
    }

    /// Take the channels for `who`; `Err` with the holder when they are
    /// taken.
    pub fn take(&self, who: Sensor) -> Result<T, Sensor> {
        match self.slot.take() {
            Some(t) => {
                self.holder.set(Some(who));
                Ok(t)
            }
            // Never `who` itself: a [`Claim`] takes once and keeps them.
            None => Err(self.holder.get().unwrap_or(who)),
        }
    }

    /// Give the channels back.
    pub fn give(&self, channels: T) {
        self.slot.set(Some(channels));
        self.holder.set(None);
    }

    /// Who holds the channels (`None`: free).
    pub fn holder(&self) -> Option<Sensor> {
        self.holder.get()
    }
}

/// One task's hold on a [`DmaShare`]: taken on [`Claim::get`], kept until
/// [`Claim::release`].
pub struct Claim<'s, T> {
    share: &'s DmaShare<T>,
    who: Sensor,
    held: Option<T>,
}

impl<'s, T> Claim<'s, T> {
    /// `who`'s claim on `share` (nothing taken yet).
    pub const fn new(share: &'s DmaShare<T>, who: Sensor) -> Self {
        Self {
            share,
            who,
            held: None,
        }
    }

    /// The channels, taken now if not held yet; `Err` with the holder
    /// when the other sensor has them.
    pub fn get(&mut self) -> Result<&mut T, Sensor> {
        if self.held.is_none() {
            self.held = Some(self.share.take(self.who)?);
        }
        self.held.as_mut().ok_or(self.who)
    }

    /// Give the channels back (no-op when not held). Call it only once the
    /// driver built from them is dropped (the borrow checker sees to it
    /// when the driver borrows them from [`Claim::get`]).
    pub fn release(&mut self) {
        if let Some(t) = self.held.take() {
            self.share.give(t);
        }
    }

    /// Whether this task holds the channels.
    pub fn held(&self) -> bool {
        self.held.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_holder_at_a_time_and_the_refusal_names_it() {
        let share = DmaShare::new(7u8);
        let mut eddy = Claim::new(&share, Sensor::EddyProbe);
        let mut accel = Claim::new(&share, Sensor::Accel);
        assert_eq!(share.holder(), None);
        assert_eq!(eddy.get().copied(), Ok(7));
        assert_eq!(share.holder(), Some(Sensor::EddyProbe));
        // Taking again while held is the same hold.
        assert_eq!(eddy.get().copied(), Ok(7));
        assert_eq!(accel.get().copied(), Err(Sensor::EddyProbe));
        assert!(!accel.held());
        eddy.release();
        assert!(!eddy.held());
        assert_eq!(share.holder(), None);
        assert_eq!(accel.get().copied(), Ok(7));
        assert_eq!(eddy.get().copied(), Err(Sensor::Accel));
        accel.release();
        accel.release();
        assert_eq!(share.holder(), None);
        assert_eq!(eddy.get().copied(), Ok(7));
    }
}
