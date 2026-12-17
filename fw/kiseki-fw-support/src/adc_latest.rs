// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The thermistor ADC task's hand-over to the motion interrupt
//! (`kiseki-fw-stm32/src/adc.rs`, shared with `kiseki-fw-rp`): per channel
//! one word, `seq << 16 | value`, written by the task after each
//! successful conversion and read by fw-core through `Thermal::adc_read`.
//!
//! A conversion that fails leaves the channel's word as it was, so its
//! sequence number does not move and the reader sees nothing new: a
//! failed, missing or stalled conversion reaches fw-core as `None`, never
//! as the last value again, and fw-core turns two reports without one into
//! `SensorStale`. Sequence 0 means "no conversion yet".

/// The next pass's sequence number: 1..=0xFFFF, never 0.
#[inline]
pub fn next_seq(seq: u32) -> u32 {
    (seq % 0xFFFF).wrapping_add(1)
}

/// The word published for a conversion `value` (12 bits kept) in pass
/// `seq`.
#[inline]
pub fn pack(seq: u32, value: u16) -> u32 {
    seq.wrapping_shl(16) | u32::from(value & 0x0FFF)
}

/// The value in `word` if its sequence number is not 0 and differs from
/// `seen` (then `seen` takes it); `None` otherwise.
#[inline]
pub fn take(word: u32, seen: &mut u16) -> Option<u16> {
    let seq = (word >> 16) as u16;
    if seq == 0 || seq == *seen {
        return None;
    }
    *seen = seq;
    Some((word & 0xFFFF) as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One task pass over two channels where `ok[i]` says whether channel
    /// i's conversion succeeded (the task's loop, `adc.rs`).
    fn pass(seq: &mut u32, words: &mut [u32; 2], ok: [Option<u16>; 2]) {
        *seq = next_seq(*seq);
        for (w, v) in words.iter_mut().zip(ok) {
            if let Some(v) = v {
                *w = pack(*seq, v);
            }
        }
    }

    #[test]
    fn a_failed_conversion_is_missing_not_the_last_value() {
        let (mut seq, mut words, mut seen) = (0u32, [0u32; 2], [0u16; 2]);
        // Nothing converted yet: nothing to take.
        assert_eq!(take(words[0], &mut seen[0]), None);
        pass(&mut seq, &mut words, [Some(2000), Some(3000)]);
        assert_eq!(take(words[0], &mut seen[0]), Some(2000));
        assert_eq!(take(words[1], &mut seen[1]), Some(3000));
        // Taken once only.
        assert_eq!(take(words[0], &mut seen[0]), None);
        // Channel 1's conversion fails: channel 0 moves on, channel 1 has
        // nothing new (the reader does not see 3000 again).
        pass(&mut seq, &mut words, [Some(2001), None]);
        assert_eq!(take(words[0], &mut seen[0]), Some(2001));
        assert_eq!(take(words[1], &mut seen[1]), None);
        // It fails for good: still nothing, pass after pass.
        for _ in 0..10 {
            pass(&mut seq, &mut words, [Some(2002), None]);
            assert_eq!(take(words[1], &mut seen[1]), None);
        }
        // It comes back with a fresh value.
        pass(&mut seq, &mut words, [Some(2003), Some(3100)]);
        assert_eq!(take(words[1], &mut seen[1]), Some(3100));
    }

    #[test]
    fn a_stalled_task_is_missing() {
        let (mut seq, mut words, mut seen) = (0u32, [0u32; 2], [0u16; 2]);
        pass(&mut seq, &mut words, [Some(1), Some(2)]);
        assert_eq!(take(words[0], &mut seen[0]), Some(1));
        // No pass in between (the task stalled): nothing new.
        assert_eq!(take(words[0], &mut seen[0]), None);
    }

    #[test]
    fn sequence_wraps_without_zero_and_values_keep_12_bits() {
        let mut s = 0xFFFE;
        s = next_seq(s);
        assert_eq!(s, 0xFFFF);
        s = next_seq(s);
        assert_eq!(s, 1);
        // A wrap past 0xFFFF never lands on the "nothing yet" value.
        for start in 0..3u32 {
            assert_ne!(next_seq(start), 0);
        }
        let mut seen = 0xFFFF;
        assert_eq!(take(pack(1, 0xFFFF), &mut seen), Some(0x0FFF));
        assert_eq!(seen, 1);
    }
}
