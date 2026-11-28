// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Mixing boot-time noise into the CAN twin-check nonce.
//!
//! The STM32G0B1 has no RNG peripheral. Two clone boards (same UID, same
//! device id, so the same discovery key) are told apart only by a per-boot
//! 32-bit nonce, so it must come from physical noise, never from the UID
//! alone (docs/protocol.md, "CAN firmware duties"). The firmware feeds
//! every raw sample it has ([`Entropy::add`]); the mixer only spreads
//! whatever unpredictability the samples carry over all 32 output bits, it
//! creates none. The entropy argument is the firmware's (`entropy.rs` in
//! kiseki-fw-stm32).
//!
//! Mixer: each sample is xored into a 64-bit state together with its index
//! and the state goes through the SplitMix64 finaliser (a bijection with
//! full avalanche), so no sample can cancel another and the order matters.

/// The SplitMix64 finaliser (Steele, Lea, Flood 2014): a 64-bit bijection.
const fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// The entropy pool.
#[derive(Debug, Clone, Copy)]
pub struct Entropy {
    h: u64,
    n: u32,
}

impl Default for Entropy {
    fn default() -> Self {
        Self::new()
    }
}

impl Entropy {
    /// An empty pool.
    pub const fn new() -> Self {
        Self {
            h: 0x9e37_79b9_7f4a_7c15,
            n: 0,
        }
    }

    /// Mix in one raw sample.
    pub fn add(&mut self, v: u32) {
        self.h = mix(self.h ^ (u64::from(v) | (u64::from(self.n) << 32)))
            .wrapping_add(0x9e37_79b9_7f4a_7c15);
        self.n = self.n.wrapping_add(1);
    }

    /// Mix in several bytes (e.g. the UID: distinct boards differ, but it
    /// is no entropy for clones).
    pub fn add_bytes(&mut self, b: &[u8]) {
        for c in b.chunks(4) {
            let mut w = [0u8; 4];
            for (d, s) in w.iter_mut().zip(c) {
                *d = *s;
            }
            self.add(u32::from_le_bytes(w));
        }
    }

    /// Samples mixed in so far.
    pub const fn samples(&self) -> u32 {
        self.n
    }

    /// The 32-bit nonce.
    pub const fn finish(&self) -> u32 {
        let x = mix(self.h ^ self.n as u64);
        (x ^ (x >> 32)) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(s: &[u32]) -> u32 {
        let mut e = Entropy::new();
        for &v in s {
            e.add(v);
        }
        e.finish()
    }

    #[test]
    fn deterministic_and_order_sensitive() {
        assert_eq!(of(&[1, 2, 3]), of(&[1, 2, 3]));
        assert_ne!(of(&[1, 2, 3]), of(&[3, 2, 1]));
        assert_ne!(of(&[0]), of(&[0, 0]));
        assert_ne!(of(&[5, 5]), of(&[]));
    }

    /// One flipped low bit in one noise sample among many fixed ones (the
    /// realistic case: only ADC LSBs differ between boots) changes about
    /// half the nonce bits, on average.
    #[test]
    fn one_lsb_avalanches() {
        let base: [u32; 64] = core::array::from_fn(|i| 0x0800 + i as u32);
        let n0 = of(&base);
        let mut total = 0u32;
        for i in 0..64 {
            let mut s = base;
            s[i] ^= 1;
            let d = (of(&s) ^ n0).count_ones();
            assert!(d > 4, "sample {i}: {d} bits");
            total += d;
        }
        let avg = total / 64;
        assert!((12..=20).contains(&avg), "average {avg}");
    }

    #[test]
    fn clones_with_the_same_uid_differ_by_noise_only() {
        let uid = [0x11u8; 12];
        let mut a = Entropy::new();
        let mut b = Entropy::new();
        a.add_bytes(&uid);
        b.add_bytes(&uid);
        assert_eq!(a.finish(), b.finish());
        a.add(1234);
        b.add(1235);
        assert_ne!(a.finish(), b.finish());
        assert_eq!(a.samples(), 4);
    }
}
