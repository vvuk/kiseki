// SPDX-License-Identifier: MIT OR Apache-2.0

//! A CAN bus in simulated time: this crate on an interpreter of the PIO, a
//! conventional controller to compare it with, and the wires between them.

#![allow(dead_code)]

pub mod frames;
pub mod pio;
pub mod reference;
pub mod world;

/// SplitMix64: the tests are the same on every run.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// `from..=to`.
    pub fn range(&mut self, from: i64, to: i64) -> i64 {
        from + (self.next() % (to - from + 1) as u64) as i64
    }
}
