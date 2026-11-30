// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Precisely timed step output: where inside its motion tick each step
//! lands (`docs/step-timing-proposal.md` sections 2, 3(a), 5; migration
//! steps 2 and 3; `docs/motion.md` "Timed step placement").
//!
//! The evaluator's sample (`kiseki-motion-eval`) stays the truth: how many
//! steps a sample carries is its whole-step delta, exactly as for the burst
//! output. This module only decides *where* inside the sample's window
//! each of those steps goes. Nothing here is bit-exact with the host and
//! nothing here is visible on the wire.
//!
//! Pieces, all `no_std`, no allocation, no panics:
//!
//! * [`Chord`]: the sample's start fraction and per-tick increment in
//!   Q.24 (32-bit), from the evaluator's Q.55 terms.
//! * [`Recip`]: the reciprocal `1 / d1` in Q.24 motion ticks per step,
//!   maintained incrementally: kept while the residual is below 2^-16,
//!   one Newton step below 2^-6 (error squared: <= 2^-12 after it), a
//!   division reseed otherwise. Below `d1 = 2^-8` step per tick the
//!   reciprocal does not fit 32 bits and each (single) step of the sample
//!   is placed by one division instead ("slow path"; at most one step per
//!   sample there).
//! * [`crossings`]: the chord crossings of one sample, Q.16 slots from the
//!   window start (one multiply per motor per sample, one add per step).
//! * [`Grid`]: slots per motion tick (S), slot length, event budget, the
//!   spacing of one motor's steps; data, not constants (G0 at 10 kHz:
//!   S = 100 x 1 us, a budget from the event interrupt's cost; the H723 playback: S = 50 x 1 us).
//! * [`Table`] / [`Frame`]: the G0 event scheme's per-tick event frames
//!   (set word per slot, occupancy bitmap, DIR words per port, a burst
//!   tail, a `ready` flag), a ring of `R` frames shared by the filler
//!   (motion context) and the [`Player`] (the event interrupt, round B).
//! * [`Filler`]: the motion context's side: places every sample of a
//!   motion tick into the frames (merging, the event budget: steps past
//!   it go to the frame's burst tail, spacing and DIR clamps, the
//!   late-fill rule), seals frames, clears them on halt.
//! * [`Player`]: the event interrupt's side, written as plain functions
//!   the handler calls (find next set bit without CLZ/CTZ, take a word,
//!   finish a frame).
//!
//! Crossing convention (pinned by tests against `Evaluator`): the
//! evaluator's whole-step position is `floor(p)`. Moving forward from
//! `p = w + f`, step `i` (1-based) happens when the chord reaches `w + i`:
//! `u_i = (i - f) / d1`. Moving backward, step `i` happens as soon as the
//! chord drops below `w - (i - 1)`: `u_i = (i - 1 + f) / |d1|`, i.e. the
//! proposal's `f' = 1 - f` on `|d1|`; from an integer position (`f = 0`)
//! the first backward step is at `u = 0`. A step at `u` goes into slot
//! `floor(u * S)` of its window, clamped into the window.
//!
//! Why frames are a ring of `R` (four), not two halves: a motor's sample
//! instants are `start + k * T` with the host's `start`, not aligned with
//! the motion interrupt's own tick, so one sample's window straddles two
//! output frames. The motion context evaluates `lead` = 2 T ahead
//! ([`LEAD_TICKS`]), every window lies at least one frame in the future,
//! and frame `f` is sealed once no sample can still write into it. The
//! ring holds the playing frame, sealed frames and the frames being
//! filled.

use core::sync::atomic::{AtomicU32, Ordering};

/// Fixed-point bits of [`Chord`] and of the reciprocal (Q.24).
pub const CHORD_BITS: u32 = 24;
const ONE: u32 = 1 << CHORD_BITS;
/// Fixed-point bits of slot positions.
pub const SLOT_BITS: u32 = 16;
/// Largest slot count per frame a [`Frame`] bitmap holds.
pub const MAX_SLOTS: usize = 128;
const MAP_WORDS: usize = MAX_SLOTS / 32;
/// Evaluation lead of a timed back end, in motion ticks: samples are
/// evaluated this many motion ticks before their instant.
pub const LEAD_TICKS: u32 = 2;
/// Most motors a [`Filler`] serves.
pub const MAX_MOTORS: usize = 8;

/// One sample's chord: start fraction and increment, Q.24.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Chord {
    /// Fraction of a microstep at the window start, `0..2^24`.
    pub frac: u32,
    /// Per-tick increment (steps per motion tick), Q.24, signed.
    pub d1: i32,
}

impl Chord {
    /// From the evaluator's Q.55 fraction (`0..2^55`) and first
    /// difference (`|d1| <= 127 * 2^55`, `D1_LIMIT`), truncated to Q.24.
    pub const fn from_q55(frac: i64, d1: i64) -> Self {
        let f = ((frac as u64) >> 31) as u32 & (ONE - 1);
        // Within D1_LIMIT the shifted value fits i32; clamp anyway.
        let d = d1 >> 31;
        let d = if d > i32::MAX as i64 {
            i32::MAX
        } else if d < (-i32::MAX) as i64 {
            -i32::MAX
        } else {
            d as i32
        };
        Self { frac: f, d1: d }
    }
}

/// `a * b` as 64 bits from 16-bit halves: four 32-bit multiplies, no
/// helper call on the Cortex-M0+.
#[inline(always)]
pub const fn wide_mul(a: u32, b: u32) -> u64 {
    let (al, ah) = (a & 0xFFFF, a >> 16);
    let (bl, bh) = (b & 0xFFFF, b >> 16);
    let ll = al.wrapping_mul(bl) as u64;
    let lh = al.wrapping_mul(bh) as u64;
    let hl = ah.wrapping_mul(bl) as u64;
    let hh = ah.wrapping_mul(bh) as u64;
    // No overflow: the sum is a * b < 2^64.
    ll.wrapping_add((lh.wrapping_add(hl)) << 16)
        .wrapping_add(hh << 32)
}

/// Below this `|d1|` (Q.24, 2^-8 step per tick) the slow path: one
/// division per sample (at most one step per sample there).
pub const SLOW_D1: u32 = 1 << 16;
/// Largest reciprocal kept (2^17 is `2^32 / 2^15`; the margin lets an
/// octave shift or a Newton step overshoot): every product below stays in
/// 32 bits.
const R_MAX: u32 = (1 << 17) + (1 << 12);
/// Residual (of 2^32, the reciprocal's one: `r md` wraps to the signed
/// residual) below which the reciprocal is kept: 2^-16.
const KEEP: u32 = 1 << 16;
/// Residual below which one Newton step is enough: 2^-6 (after it the
/// relative error is at most 2^-12 plus rounding).
const NEWTON: u32 = 1 << 26;

/// How [`Recip::update`] obtained the reciprocal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecipKind {
    /// Last sample's value was still within 2^-16.
    Kept,
    /// One Newton step.
    Newton,
    /// A division (first use, after rest, or a large change).
    Reseed,
    /// `|d1|` below [`SLOW_D1`]: no reciprocal.
    Slow,
}

/// The reciprocal of a Q.24 increment `d`, in 32 bits: `d` is normalised
/// to a 16-bit mantissa `md = round(d >> e)` (`2^15 <= md < 2^16`, so
/// `1 <= e <= 15` above [`SLOW_D1`]) and `r ~ 2^32 / md` (`2^16 < r <=
/// 2^17`), maintained across samples: kept while `|r md - 2^32|` (the
/// product wraps to the signed residual) is below 2^-16, one Newton step
/// below 2^-6, a 32-bit division otherwise. A small change across an
/// octave of `d` only shifts `r`. Every product is a single 32-bit
/// multiply on the Cortex-M0+ (no 64-bit arithmetic); relative error at
/// most 2^-16 (mantissa) plus 2^-16 (kept) or 2^-12 (after a Newton
/// step).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Recip {
    r: u32,
    e: u32,
}

impl Recip {
    /// The reciprocal for `d` (Q.24, magnitude), updated from the last
    /// one.
    #[inline]
    pub fn update(&mut self, d: u32) -> RecipKind {
        if d <= SLOW_D1 {
            return RecipKind::Slow;
        }
        // d > 2^16: e >= 1. Binary search for the bit length (no CLZ).
        let mut e = 0u32;
        let mut y = d >> 16;
        if y >= 1 << 8 {
            e = 8;
            y >>= 8;
        }
        if y >= 1 << 4 {
            e |= 4;
            y >>= 4;
        }
        if y >= 1 << 2 {
            e = e.wrapping_add(2);
            y >>= 2;
        }
        if y >= 1 << 1 {
            e = e.wrapping_add(1);
            y >>= 1;
        }
        e = e.wrapping_add(y);
        // Rounded, saturated below 2^16.
        let md = (d.wrapping_add(1 << e.wrapping_sub(1)) >> e).min(0xFFFF);
        if e != self.e {
            // A small change across an octave: the mantissa halved or
            // doubled, so r doubles or halves (a large change reseeds).
            if self.r != 0 && e == self.e.wrapping_add(1) {
                self.r <<= 1;
            } else if self.r != 0 && e.wrapping_add(1) == self.e {
                self.r >>= 1;
            } else {
                self.r = 0;
            }
            self.e = e;
        }
        // r md ~ 2^32. First without wrapping, at quarter precision ((md /
        // 4) r < 2^32 for r <= R_MAX): within 2^-4 of 2^30, the wrapped
        // full product is then the exact signed residual (a stale r twice
        // too large would wrap to a small residual: excluded here).
        if self.r != 0 && self.r <= R_MAX {
            let coarse = (md >> 2).wrapping_mul(self.r).wrapping_sub(1 << 30) as i32;
            if coarse.unsigned_abs() < 1 << 26 {
                let err = md.wrapping_mul(self.r) as i32;
                let mag = err.unsigned_abs();
                if mag <= KEEP {
                    return RecipKind::Kept;
                }
                if mag <= NEWTON {
                    // r' = r - r err / 2^32: r <= R_MAX, |err >> 13| <= 2^13.
                    let c = (self.r as i32).wrapping_mul(err >> 13) >> 19;
                    self.r = ((self.r as i32).wrapping_sub(c) as u32).min(R_MAX);
                    return RecipKind::Newton;
                }
            }
        }
        // md >= 2^15: ceil(2^32 / md) is at most 2^17. Rounded up, so a
        // crossing on an exact slot edge (integer speeds) is not placed a
        // slot early.
        self.r = (u32::MAX.checked_div(md).unwrap_or(0)).wrapping_add(1);
        RecipKind::Reseed
    }

    /// Q.16 slots per step on a grid of `s` slots per tick: `s 2^40 / d =
    /// s r 2^(8 - e)` (below 2^32 for `s <= 128`).
    #[inline(always)]
    pub fn inc(&self, s: u32) -> u32 {
        let v = s.wrapping_mul(self.r);
        if self.e <= 8 {
            v << 8u32.wrapping_sub(self.e)
        } else {
            v >> self.e.wrapping_sub(8).min(31)
        }
    }

    /// The first crossing, Q.16 slots from the window start, for a distance
    /// `x1 <= 2^24` (Q.24 steps) to it: `x1 s 2^16 / d = (x1 r) s / 2^(16 +
    /// e)`, with `x1 r` from two 32-bit multiplies (split at bit 10) and
    /// the low 7 bits of it dropped before the multiply by `s` (error
    /// below 2^-9 slot).
    #[inline(always)]
    pub fn first(&self, x1: u32, s: u32) -> u32 {
        let hi = (x1 >> 10).wrapping_mul(self.r);
        let lo = (x1 & 1023).wrapping_mul(self.r);
        // q = x1 r / 2^10 (< 2^32), (q >> 7) s < 2^32 for s <= 128; each
        // truncation rounded up (with the reciprocal's rounding: an exact
        // slot edge stays on its slot).
        let q = hi.wrapping_add(lo.wrapping_add(1023) >> 10);
        let sh = self.e.wrapping_sub(1).min(31);
        ((q.wrapping_add(127) >> 7).wrapping_mul(s)).wrapping_add((1u32 << sh).wrapping_sub(1))
            >> sh
    }
}

/// The chord crossings of one sample: ideal step positions, Q.16 slots
/// from the window start, in order. At most `|steps|` items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crossings {
    pos: u32,
    inc: u32,
    left: u32,
    end: u32,
}

impl Iterator for Crossings {
    type Item = u32;
    #[inline]
    fn next(&mut self) -> Option<u32> {
        if self.left == 0 {
            return None;
        }
        self.left = self.left.wrapping_sub(1);
        let p = self.pos.min(self.end);
        self.pos = self.pos.saturating_add(self.inc);
        Some(p)
    }
}

impl Crossings {
    /// Steps left.
    pub const fn left(&self) -> u32 {
        self.left
    }
}

/// The crossings of a sample with `steps` steps (sign = direction) on
/// `chord`, on a window of `slots` slots (`<= 255`); `recip` is the
/// motor's reciprocal state. Returns the crossings and how the
/// reciprocal was obtained. Positions are clamped to the window end
/// (`slots << 16`).
#[inline]
pub fn crossings(
    chord: Chord,
    steps: i32,
    slots: u16,
    recip: &mut Recip,
) -> (Crossings, RecipKind) {
    let n = steps.unsigned_abs();
    let s = u32::from(slots.min(255));
    let end = s << SLOT_BITS;
    let d = chord.d1.unsigned_abs();
    let f = chord.frac & (ONE - 1);
    // Distance to the first crossing, Q.24 steps (<= 2^24).
    let x1 = if steps >= 0 { ONE.wrapping_sub(f) } else { f };
    let kind = if n == 0 {
        RecipKind::Kept
    } else {
        recip.update(d)
    };
    // As the filler: the increment and the first crossing from the
    // reciprocal, or one division on the slow path.
    let (pos, inc) = if kind == RecipKind::Slow || n == 0 {
        (first_q16(x1, d, s), u32::MAX)
    } else {
        (recip.first(x1, s), recip.inc(s))
    };
    (
        Crossings {
            pos,
            inc,
            left: n,
            end,
        },
        kind,
    )
}

/// Slot grid and limits of a timed back end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    /// Slots per motion tick (S), `4..=MAX_SLOTS`.
    pub slots: u16,
    /// Device ticks per slot (S x this = the motion tick).
    pub slot_ticks: u32,
    /// Most step events (occupied slots) per frame: a step that would open
    /// a new event in a full frame goes to that frame's burst tail instead
    /// (rounds shared by every motor, played back to back after the slot
    /// events), so a frame never costs the player more than `budget` events
    /// plus its tail (`u16::MAX`: no budget). Applied as the steps are
    /// placed, O(1) per step.
    pub budget: u16,
    /// Least slots between two steps of one motor on the precise path
    /// (the coarse path packs them one slot apart).
    pub gap: u16,
}

impl Grid {
    /// G0B1 at 10 kHz: 100 slots of 1 us (8 device ticks), the event
    /// budget the event interrupt's cost allows
    /// ([`crate::step_play::G0_TIMED`]), two-slot spacing.
    pub const G0_10KHZ: Grid = Grid {
        slots: 100,
        slot_ticks: 8,
        budget: crate::step_play::G0_TIMED.events as u16,
        gap: 2,
    };
    /// H723 playback at 20 kHz: 50 slots of 1 us (not built yet; the
    /// placement is shared).
    pub const H7_20KHZ: Grid = Grid {
        slots: 50,
        slot_ticks: 8,
        budget: u16::MAX,
        gap: 2,
    };

    /// Usable: slot count within the bitmap, a gap below a quarter tick.
    pub const fn valid(&self) -> bool {
        self.slots >= 4
            && self.slots as usize <= MAX_SLOTS
            && self.slot_ticks >= 1
            && self.gap >= 1
            && self.gap <= self.slots / 4
    }

    /// Device ticks per motion tick.
    pub const fn motion_ticks(&self) -> u32 {
        self.slot_ticks.wrapping_mul(self.slots as u32)
    }
}

/// One output frame (one motion tick) of the event table. Written by the
/// filler while unsealed, read and cleared by the player once `ready`.
/// Small fields first (`repr(C)`): short load offsets on the Cortex-M0+.
#[repr(C)]
pub struct Frame<const S: usize, const T: usize, const DP: usize> {
    /// Occupied slots (kept by the filler as it creates events; reset by
    /// the player's `end`): the seal-time budget check, no popcount.
    events: AtomicU32,
    map: [AtomicU32; MAP_WORDS],
    tail_len: AtomicU32,
    start: AtomicU32,
    ready: AtomicU32,
    dir: [AtomicU32; DP],
    set: [AtomicU32; S],
    tail: [AtomicU32; T],
}

impl<const S: usize, const T: usize, const DP: usize> Frame<S, T, DP> {
    const fn new() -> Self {
        Self {
            set: [const { AtomicU32::new(0) }; S],
            map: [const { AtomicU32::new(0) }; MAP_WORDS],
            dir: [const { AtomicU32::new(0) }; DP],
            tail: [const { AtomicU32::new(0) }; T],
            tail_len: AtomicU32::new(0),
            events: AtomicU32::new(0),
            start: AtomicU32::new(0),
            ready: AtomicU32::new(0),
        }
    }

    fn clear(&self) {
        // Only occupied slots carry a word.
        for (w, m) in self.map.iter().enumerate() {
            let mut bits = m.load(Ordering::Relaxed);
            while bits != 0 {
                let b = lowest_bit_index(bits);
                bits &= bits.wrapping_sub(1);
                if let Some(x) = self.set.get(w.wrapping_mul(32).wrapping_add(b as usize)) {
                    x.store(0, Ordering::Relaxed);
                }
            }
            m.store(0, Ordering::Relaxed);
        }
        for d in &self.dir {
            d.store(0, Ordering::Relaxed);
        }
        let n = self.tail_len.load(Ordering::Relaxed) as usize;
        for t in self.tail.iter().take(n) {
            t.store(0, Ordering::Relaxed);
        }
        self.tail_len.store(0, Ordering::Relaxed);
        self.events.store(0, Ordering::Relaxed);
    }

    #[cfg(test)]
    fn occupied(&self, slot: usize) -> bool {
        self.word(slot) != 0
    }

    /// OR `mask` (non-zero, a motor without a step in `slot`) into `slot`
    /// unless that would make a new event in a frame that already holds
    /// `cap`: `false` then (nothing written; the caller sends the step to
    /// the tail). A slot is occupied exactly when its word is non-zero; a
    /// new event sets its bitmap bit and counts.
    #[inline(always)]
    fn put(&self, slot: usize, mask: u32, cap: u32) -> bool {
        let Some(x) = self.set.get(slot) else {
            return true;
        };
        let old = x.load(Ordering::Relaxed);
        if old == 0 {
            if self.events.load(Ordering::Relaxed) >= cap {
                return false;
            }
            self.mark(slot);
        }
        x.store(old | mask, Ordering::Relaxed);
        true
    }

    /// Nothing to play: no event, no tail round, no DIR word.
    fn idle(&self) -> bool {
        self.events.load(Ordering::Relaxed) == 0
            && self.tail_len.load(Ordering::Relaxed) == 0
            && self.dir.iter().all(|d| d.load(Ordering::Relaxed) == 0)
    }

    /// Set `slot`'s bitmap bit and count the event.
    #[inline(always)]
    fn mark(&self, slot: usize) {
        if let Some(m) = self.map.get(slot >> 5) {
            let v = m.load(Ordering::Relaxed);
            m.store(v | (1 << (slot & 31)), Ordering::Relaxed);
        }
        let e = self.events.load(Ordering::Relaxed);
        self.events.store(e.wrapping_add(1), Ordering::Relaxed);
    }

    /// Remove `bits` from `slot` (the late-fill move); an
    /// emptied slot leaves the bitmap and the count.
    fn take(&self, slot: usize, bits: u32) {
        let Some(x) = self.set.get(slot) else {
            return;
        };
        let w = x.load(Ordering::Relaxed);
        let left = w & !bits;
        x.store(left, Ordering::Relaxed);
        if w != 0 && left == 0 {
            if let Some(m) = self.map.get(slot >> 5) {
                let v = m.load(Ordering::Relaxed);
                m.store(v & !(1 << (slot & 31)), Ordering::Relaxed);
            }
            let e = self.events.load(Ordering::Relaxed);
            self.events.store(e.saturating_sub(1), Ordering::Relaxed);
        }
    }

    fn word(&self, slot: usize) -> u32 {
        self.set.get(slot).map_or(0, |x| x.load(Ordering::Relaxed))
    }

    /// Put `mask` into the first tail round that has none of its bits yet
    /// (tails of different motors share rounds, one motor's never do).
    /// `false`: the tail is full (the step is lost; the caller counts it,
    /// which latches a fault).
    fn push_tail(&self, mask: u32) -> bool {
        self.push_tail_from(mask, 0).is_some()
    }

    /// [`Frame::push_tail`] searching from round `from` (a hint: every
    /// earlier round already holds `mask`, or the hint is stale and only
    /// wastes rounds); the round used.
    fn push_tail_from(&self, mask: u32, from: usize) -> Option<usize> {
        let n = self.tail_len.load(Ordering::Relaxed) as usize;
        for (r, x) in self.tail.iter().enumerate().skip(from) {
            let w = x.load(Ordering::Relaxed);
            if w & mask == 0 {
                x.store(w | mask, Ordering::Relaxed);
                if r >= n {
                    self.tail_len
                        .store(r.wrapping_add(1) as u32, Ordering::Relaxed);
                }
                return Some(r);
            }
        }
        None
    }

    /// Events (occupied slots) in this frame: the bitmap's population
    /// count (software: the M0+ has no POPCNT; diagnostics and tests).
    pub fn events(&self) -> u32 {
        self.map.iter().fold(0u32, |a, m| {
            let mut v = m.load(Ordering::Relaxed);
            v = v.wrapping_sub((v >> 1) & 0x5555_5555);
            v = (v & 0x3333_3333).wrapping_add((v >> 2) & 0x3333_3333);
            v = (v.wrapping_add(v >> 4)) & 0x0F0F_0F0F;
            a.wrapping_add(v.wrapping_mul(0x0101_0101) >> 24)
        })
    }
}

/// Index of the lowest set bit of `x` (`x != 0`) without CLZ/CTZ: isolate
/// it, a de Bruijn multiply, a 32-entry table. `x == 0` returns 0.
#[inline(always)]
pub fn lowest_bit_index(x: u32) -> u32 {
    const DEBRUIJN: u32 = 0x077C_B531;
    const TABLE: [u8; 32] = [
        0, 1, 28, 2, 29, 14, 24, 3, 30, 22, 20, 15, 25, 17, 4, 8, 31, 27, 13, 23, 21, 19, 16, 7,
        26, 12, 18, 6, 11, 5, 10, 9,
    ];
    let b = x & x.wrapping_neg();
    let i = (b.wrapping_mul(DEBRUIJN) >> 27) as usize;
    TABLE.get(i).copied().map_or(0, u32::from)
}

/// `Frame::ready` of a sealed frame with nothing to play (no event, tail
/// round or DIR word): the player passes it with one load and one store
/// ([`Player::pass_idle`]).
const READY_IDLE: u32 = 1;
/// `Frame::ready` of a sealed frame with something to play.
const READY_WORK: u32 = 2;

/// The event table: a ring of `R` frames (`R` a power of two, at most
/// eight; the firmware uses eight), `S` slot words each, a burst tail of
/// `T` rounds, `DP` DIR ports.
pub struct Table<const R: usize, const S: usize, const T: usize, const DP: usize> {
    frames: [Frame<S, T, DP>; R],
    /// Absolute number of the frame the player is in (or waits for).
    playing: AtomicU32,
}

impl<const R: usize, const S: usize, const T: usize, const DP: usize> Default
    for Table<R, S, T, DP>
{
    fn default() -> Self {
        Self::new()
    }
}

impl<const R: usize, const S: usize, const T: usize, const DP: usize> Table<R, S, T, DP> {
    /// Empty table (const: a `static`).
    pub const fn new() -> Self {
        const {
            assert!(R.is_power_of_two() && R >= 4 && R <= 8 && S <= MAX_SLOTS);
        }
        Self {
            frames: [const { Frame::new() }; R],
            playing: AtomicU32::new(0),
        }
    }

    #[inline(always)]
    fn frame(&self, abs: u32) -> Option<&Frame<S, T, DP>> {
        // R is a power of two (checked in `new`).
        self.frames.get((abs as usize) & R.wrapping_sub(1))
    }

    /// Start tick of frame `abs` if it is sealed (not yet played): lets a
    /// handler (or a simulated player) look before [`Player::begin`].
    pub fn sealed_start(&self, abs: u32) -> Option<u32> {
        self.sealed(abs).map(|(s, _)| s)
    }

    /// Start tick of frame `abs` and whether it has nothing to play (no
    /// event, tail round or DIR word), if it is sealed.
    #[inline(always)]
    pub fn sealed(&self, abs: u32) -> Option<(u32, bool)> {
        let f = self.frame(abs)?;
        let r = f.ready.load(Ordering::Acquire);
        if r == 0 {
            return None;
        }
        Some((f.start.load(Ordering::Relaxed), r == READY_IDLE))
    }

    /// The frame with absolute number `abs` (diagnostics and tests).
    pub fn frame_at(&self, abs: u32) -> Option<&Frame<S, T, DP>> {
        self.frame(abs)
    }
}

/// A motor's output bits: BSRR words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MotorBits {
    /// STEP active word (set half for an active-high pin, reset half for
    /// active low); the inactive word is the same with halves swapped.
    pub step: u32,
    /// DIR port index (`< DP`).
    pub dir_port: u8,
    /// DIR word for forward steps.
    pub dir_fwd: u32,
    /// DIR word for backward steps.
    pub dir_rev: u32,
}

/// One sample handed to [`Filler::fill`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Job {
    /// Motor index (`< M`).
    pub motor: u8,
    /// The evaluator's step count (sign = direction); exact.
    pub steps: i32,
    /// The sample's chord.
    pub chord: Chord,
    /// Device tick of the window start (the sample's instant).
    pub at: u32,
}

/// Statistics of the timed output (device-local).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Steps placed.
    pub steps: u32,
    /// Reciprocal kept / Newton / reseeded / slow path (per motor sample;
    /// a sample at the previous sample's increment counts as kept).
    pub recip: [u32; 4],
    /// Steps the event budget ([`Grid::budget`]) sent to a frame's burst
    /// tail (the frame already held `budget` events).
    pub merged: u32,
    /// Motor samples that took the coarse path (no room at `gap`).
    pub coarse: u32,
    /// Steps that went into a frame's burst tail (no slot left).
    pub tail: u32,
    /// Steps moved later than their slot by the late-fill rule.
    pub late_steps: u32,
    /// Fills or seals that found their window (partly) in the past.
    pub late_fills: u32,
    /// Steps discarded by [`Filler::clear`].
    pub discarded: u32,
    /// Motor samples whose window the ring's free frames cut (a player
    /// late by `R - 3` frames or more; placement compressed, counts exact).
    pub clamped: u32,
    /// Seals deferred because the player still held the frame's ring
    /// slot.
    pub seal_waits: u32,
    /// Steps that could not be placed (a full burst tail, a full ring):
    /// the count would be wrong, so [`Filler::fault`] latches.
    pub lost: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Track {
    /// Absolute slot number (frame x S + slot, wrapping) of the last
    /// placed step, when `placed`. Absolute, so sealing a frame touches no
    /// track.
    last: u32,
    placed: bool,
    /// Direction of the last step: 0 none yet (or forgotten by a clear:
    /// the next step writes DIR), 1 forward, -1 backward.
    dir: i8,
    recip: Recip,
    /// `|d1|` the reciprocal and `inc` belong to (0: none yet).
    d: u32,
    /// Q.16 slots per step at `d` (`u32::MAX`: the slow path, at most one
    /// step per sample).
    inc: u32,
    /// Frame (absolute) of this motor's last tail step and the round
    /// after it: the next tail step of this motor in that frame searches
    /// from there (O(1) per step; a stale hint only wastes rounds).
    tail_frame: u32,
    tail_next: u8,
}

const NEVER: i32 = i32::MIN / 4;

impl Track {
    const fn new() -> Self {
        Self {
            last: 0,
            placed: false,
            dir: 0,
            recip: Recip { r: 0, e: 0 },
            d: 0,
            inc: u32::MAX,
            tail_frame: 0,
            tail_next: 0,
        }
    }
}

/// `k` (a slot index from the base, `0 <= k < R * S`) as frame offset and
/// slot, by subtraction (no division on the Cortex-M0+). Negative `k` is
/// slot 0 of the base frame.
#[inline(always)]
fn split(k: i32, s: i32) -> (u32, i32) {
    let mut f = 0u32;
    let mut r = k.max(0);
    while r >= s && s > 0 {
        r = r.wrapping_sub(s);
        f = f.wrapping_add(1);
    }
    (f, r)
}

/// `tick` as Q.16 slots from `base_tick`: one shift on a power-of-two
/// slot length (the firmware's), a division otherwise (host, simulator).
/// Clamped to +-2^30 Q.16 (far outside any ring), so the shift stays in
/// range.
#[inline(always)]
fn q16_of(tick: u32, base_tick: u32, shift: Option<u32>, slot_ticks: u32) -> i32 {
    let dt = tick.wrapping_sub(base_tick) as i32;
    match shift {
        Some(sh) => {
            let lim = (1i32 << 30) >> sh;
            dt.clamp(lim.wrapping_neg(), lim) << sh
        }
        None => q16_div(dt, slot_ticks),
    }
}

#[cold]
#[inline(never)]
fn q16_div(dt: i32, slot_ticks: u32) -> i32 {
    (i64::from(dt) << SLOT_BITS)
        .checked_div(i64::from(slot_ticks))
        .unwrap_or(0)
        .clamp(i64::from(-(1i32 << 30)), i64::from(1i32 << 30)) as i32
}

impl Fill {
    #[inline(always)]
    fn q16(&self, tick: u32) -> i32 {
        q16_of(tick, self.base_tick, self.q16_shift, self.slot_ticks)
    }
}

/// The per-fill constants of the placement (computed once per fill).
#[derive(Clone, Copy)]
struct Fill {
    s: i32,
    gap: i32,
    /// `gap` in Q.16 slots.
    gap_q16: u32,
    /// `S << 16`: a window's end from its start.
    s_q16: u32,
    /// `earliest` in Q.16.
    earliest_q16: i32,
    base_tick: u32,
    q16_shift: Option<u32>,
    slot_ticks: u32,
    /// No step before this slot (relative to the base): now + 1 slot.
    earliest: i32,
    /// Last slot the ring's free frames hold (relative to the base).
    limit: i32,
    base: u32,
    base_slot: u32,
    /// [`Grid::budget`].
    cap: u32,
}

/// The motion context's side of the timed output for `M` motors.
pub struct Filler<const M: usize> {
    grid: Grid,
    bits: [MotorBits; M],
    tracks: [Track; M],
    /// Absolute number of the base frame (the oldest unsealed).
    base: u32,
    /// Absolute slot number of the base frame's slot 0 (`base x S`,
    /// wrapping).
    base_slot: u32,
    /// Device tick at which the base frame starts.
    base_tick: u32,
    /// `16 - log2(slot_ticks)` when the slot length is a power of two of
    /// at most 2^16 ticks (a shift converts ticks to Q.16 slots), else
    /// `None` (a division: host and simulator grids only).
    q16_shift: Option<u32>,
    /// Statistics.
    pub stats: Stats,
}

impl<const M: usize> Filler<M> {
    /// A filler on `grid` whose frame 0 starts at device tick `start`.
    /// `None` when the grid is not [`Grid::valid`] or `M` exceeds
    /// [`MAX_MOTORS`].
    pub fn new(grid: Grid, bits: [MotorBits; M], start: u32) -> Option<Self> {
        if !grid.valid() || M > MAX_MOTORS {
            return None;
        }
        let st = grid.slot_ticks;
        let q16_shift = (st.is_power_of_two() && st.trailing_zeros() <= SLOT_BITS)
            .then(|| SLOT_BITS.wrapping_sub(st.trailing_zeros()));
        Some(Self {
            grid,
            bits,
            tracks: [const { Track::new() }; M],
            base: 0,
            base_slot: 0,
            base_tick: start,
            q16_shift,
            stats: Stats::default(),
        })
    }

    /// A step was lost (see [`Stats::lost`]): the board latches a fault.
    pub const fn fault(&self) -> bool {
        self.stats.lost != 0
    }

    /// The grid.
    pub const fn grid(&self) -> Grid {
        self.grid
    }

    /// Device tick at which the base (oldest unsealed) frame starts.
    pub const fn base_tick(&self) -> u32 {
        self.base_tick
    }

    /// Absolute number of the base frame.
    pub const fn base(&self) -> u32 {
        self.base
    }

    /// `tick` as Q.16 slots from the base frame's start (signed: before
    /// it is negative). Ticks are clamped to +-2^18 slot lengths... in
    /// practice a few frames: one shift on the firmware's grid.
    #[inline(always)]
    pub fn slot_q16(&self, tick: u32) -> i32 {
        q16_of(tick, self.base_tick, self.q16_shift, self.grid.slot_ticks)
    }

    fn frames_ahead<const R: usize, const S: usize, const T: usize, const DP: usize>(
        &self,
        table: &Table<R, S, T, DP>,
    ) -> i32 {
        // Frames from the base the ring may hold: R minus the frames the
        // player has not finished yet (the playing one and sealed ones).
        // 0: the ring is full (the playing frame and R - 1 sealed ones);
        // nothing may be written, the fill refuses and latches.
        let playing = table.playing.load(Ordering::Acquire);
        let behind = self.base.wrapping_sub(playing) as i32;
        (R as i32).saturating_sub(behind.clamp(0, R as i32))
    }

    /// Place every sample of one motion tick (`jobs`, in evaluation order).
    /// `now`: the device tick at the fill (steps are never placed before
    /// it plus one slot: the late-fill rule). Every step of every job is
    /// placed (count exact) or counted as lost ([`Filler::fault`]); see
    /// [`Stats`] for what had to give. The event budget is applied when a
    /// frame is sealed ([`Filler::seal`]).
    pub fn fill<const R: usize, const S: usize, const T: usize, const DP: usize>(
        &mut self,
        table: &Table<R, S, T, DP>,
        jobs: &[Job],
        now: u32,
    ) {
        if jobs.is_empty() {
            return;
        }
        let s = i32::from(self.grid.slots);
        let ahead = self.frames_ahead(table);
        if ahead == 0 {
            // The player holds every frame: writing would alias one it has
            // not played. Refuse; the count is wrong now, so latch.
            let total = jobs
                .iter()
                .fold(0u32, |a, j| a.saturating_add(j.steps.unsigned_abs()));
            self.stats.lost = self.stats.lost.saturating_add(total);
            return;
        }
        let earliest = (self.slot_q16(now) >> SLOT_BITS).saturating_add(1).max(0);
        let c = Fill {
            s,
            gap: i32::from(self.grid.gap),
            gap_q16: u32::from(self.grid.gap) << SLOT_BITS,
            s_q16: (s as u32) << SLOT_BITS,
            earliest_q16: earliest << SLOT_BITS,
            base_tick: self.base_tick,
            q16_shift: self.q16_shift,
            slot_ticks: self.grid.slot_ticks,
            earliest,
            // At most 8 frames of at most 128 slots.
            limit: ahead.wrapping_mul(s).wrapping_sub(1),
            base: self.base,
            base_slot: self.base_slot,
            cap: u32::from(self.grid.budget),
        };
        for j in jobs {
            if j.steps == 0 {
                continue;
            }
            let mi = usize::from(j.motor);
            let (Some(t), Some(b)) = (self.tracks.get_mut(mi), self.bits.get(mi)) else {
                continue;
            };
            place(table, &c, &mut self.stats, t, b, j);
        }
    }

    /// Seal every frame that ends at or before `horizon` (device tick: no
    /// sample still to be evaluated can reach it; the motion context
    /// passes now + [`LEAD_TICKS`] motion ticks). A frame that already
    /// began (`now` past its start) first has its past steps moved to the
    /// first free future slots (late-fill rule; count exact). The event
    /// budget needs nothing here: [`Filler::fill`] applied it.
    pub fn seal<const R: usize, const S: usize, const T: usize, const DP: usize>(
        &mut self,
        table: &Table<R, S, T, DP>,
        horizon: u32,
        now: u32,
    ) -> Sealed {
        let mt = self.grid.motion_ticks();
        let mut out = Sealed {
            frames: 0,
            work: false,
        };
        while (horizon.wrapping_sub(self.base_tick.wrapping_add(mt)) as i32) >= 0 {
            let Some(f) = table.frame(self.base) else {
                break;
            };
            // Never seal into a ring slot the player has not finished with
            // (the base frame R behind it); wait for it to catch up.
            let playing = table.playing.load(Ordering::Acquire);
            if self.base.wrapping_sub(playing) as i32 >= R as i32 {
                self.stats.seal_waits = self.stats.seal_waits.wrapping_add(1);
                break;
            }
            let into = now.wrapping_sub(self.base_tick) as i32;
            if into >= 0 {
                self.relocate_late(f, into as u32);
            }
            let idle = f.idle();
            out.work |= !idle;
            f.start.store(self.base_tick, Ordering::Relaxed);
            // The player tells an idle frame from this word alone.
            f.ready.store(
                if idle { READY_IDLE } else { READY_WORK },
                Ordering::Release,
            );
            self.base = self.base.wrapping_add(1);
            self.base_slot = self.base_slot.wrapping_add(u32::from(self.grid.slots));
            self.base_tick = self.base_tick.wrapping_add(mt);
            out.frames = out.frames.wrapping_add(1);
        }
        out
    }

    /// Sealed frames the player has not finished (the playing one
    /// included): how far it is behind the filler.
    pub fn backlog<const R: usize, const S: usize, const T: usize, const DP: usize>(
        &self,
        table: &Table<R, S, T, DP>,
    ) -> u32 {
        self.base
            .wrapping_sub(table.playing.load(Ordering::Relaxed))
            .min(R as u32)
    }

    /// Move the steps in slots before the current one (`into` device ticks
    /// after the frame start) to the first slots after it where that motor
    /// has no step (one slot apart), the rest to the tail. Cold: the
    /// motion context ran late.
    #[cold]
    #[inline(never)]
    fn relocate_late<const S: usize, const T: usize, const DP: usize>(
        &mut self,
        f: &Frame<S, T, DP>,
        into: u32,
    ) {
        let s = usize::from(self.grid.slots);
        let cur = into
            .checked_div(self.grid.slot_ticks)
            .unwrap_or(0)
            .saturating_add(1) as usize;
        let cur = cur.min(s);
        let mut carry = [0u32; MAX_MOTORS];
        let mut any = false;
        for k in 0..cur {
            let w = f.word(k);
            if w == 0 {
                continue;
            }
            for (c, b) in carry.iter_mut().zip(self.bits.iter()) {
                if b.step != 0 && w & b.step == b.step {
                    *c = c.wrapping_add(1);
                    any = true;
                }
            }
            f.take(k, w);
        }
        if !any {
            return;
        }
        self.stats.late_fills = self.stats.late_fills.wrapping_add(1);
        for k in cur..s {
            let w = f.word(k);
            let mut add = 0;
            for (c, b) in carry.iter_mut().zip(self.bits.iter()) {
                if *c > 0 && w & b.step == 0 {
                    add |= b.step;
                    *c = c.wrapping_sub(1);
                    self.stats.late_steps = self.stats.late_steps.wrapping_add(1);
                }
            }
            if add != 0 && !f.put(k, add, u32::from(self.grid.budget)) {
                // The frame holds its budget of events: these go to the
                // tail below.
                for (c, b) in carry.iter_mut().zip(self.bits.iter()) {
                    if add & b.step != 0 {
                        *c = c.wrapping_add(1);
                        self.stats.late_steps = self.stats.late_steps.wrapping_sub(1);
                    }
                }
            }
        }
        for (c, b) in carry.iter_mut().zip(self.bits.iter()) {
            while *c > 0 {
                if f.push_tail(b.step) {
                    self.stats.tail = self.stats.tail.wrapping_add(1);
                } else {
                    self.stats.lost = self.stats.lost.wrapping_add(1);
                }
                *c = c.wrapping_sub(1);
            }
        }
    }

    /// Fault (the firmware no longer trusts itself): clear every step not
    /// yet played (and the rest of the playing one), forget the tracks.
    /// Sealed frames stay sealed, empty, so a player that lags passes
    /// through them on its schedule (no resynchronisation needed); the
    /// frames being filled stay unsealed. Every motor's next step writes
    /// its DIR word again (the dropped frames may have held a reversal).
    /// Call with the event interrupt masked. Returns the steps discarded.
    pub fn clear<const R: usize, const S: usize, const T: usize, const DP: usize>(
        &mut self,
        table: &Table<R, S, T, DP>,
    ) -> u32 {
        let mut gone = 0u32;
        for f in &table.frames {
            for k in 0..S {
                let w = f.word(k);
                for b in &self.bits {
                    if b.step != 0 && w & b.step == b.step {
                        gone = gone.wrapping_add(1);
                    }
                }
            }
            let n = f.tail_len.load(Ordering::Relaxed) as usize;
            for t in f.tail.iter().take(n) {
                let w = t.load(Ordering::Relaxed);
                for b in &self.bits {
                    if b.step != 0 && w & b.step == b.step {
                        gone = gone.wrapping_add(1);
                    }
                }
            }
            f.clear();
        }
        for t in &mut self.tracks {
            t.placed = false;
            t.tail_next = 0;
            t.dir = 0;
        }
        self.stats.discarded = self.stats.discarded.wrapping_add(gone);
        gone
    }
}

/// What [`Filler::seal`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sealed {
    /// Frames sealed.
    pub frames: u32,
    /// One of them has something to play (an event, a tail round or a DIR
    /// word): a waiting player needs a kick.
    pub work: bool,
}

/// The slow path's first crossing (Q.16 slots from the window start):
/// one 64/32 division, below [`SLOW_D1`] (at most one step per sample).
#[cold]
#[inline(never)]
fn first_q16(x1: u32, d: u32, s: u32) -> u32 {
    let u1 = if d == 0 {
        ONE
    } else {
        (u64::from(x1) << CHORD_BITS)
            .checked_div(u64::from(d))
            .unwrap_or(0)
            .min(u64::from(ONE)) as u32
    };
    // u1 <= 2^24, s <= 255: the product fits 32 bits.
    u1.wrapping_mul(s) >> (CHORD_BITS - SLOT_BITS)
}

/// The reciprocal and the per-step increment for a new `|d1|` (the
/// common cruise case, the same `|d1|` as the last sample, skips this).
#[inline(never)]
fn recip_change(t: &mut Track, stats: &mut Stats, d: u32, s: u32) {
    let kind = t.recip.update(d);
    t.d = d;
    t.inc = if kind == RecipKind::Slow {
        u32::MAX
    } else {
        t.recip.inc(s)
    };
    if let Some(x) = stats.recip.get_mut(kind as usize) {
        *x = x.wrapping_add(1);
    }
}

/// Place one job's steps (count exact): the common case here (same
/// direction, not late, steps naturally at least `gap` apart, room), every
/// other case in [`place_slow`]. Out of line: one call per motor sample
/// with its few values in registers.
#[inline(never)]
fn place<const R: usize, const S: usize, const T: usize, const DP: usize>(
    table: &Table<R, S, T, DP>,
    c: &Fill,
    stats: &mut Stats,
    t: &mut Track,
    b: &MotorBits,
    j: &Job,
) {
    let n = j.steps.unsigned_abs();
    let su = c.s as u32;
    stats.steps = stats.steps.wrapping_add(n);
    // The reciprocal and the increment change only with `d`: at constant
    // speed (d2 = 0 exactly) nothing is recomputed.
    let d = j.chord.d1.unsigned_abs();
    if d == t.d {
        if let Some(x) = stats.recip.first_mut() {
            *x = x.wrapping_add(1);
        }
    } else {
        recip_change(t, stats, d, su);
    }
    let f = j.chord.frac & (ONE - 1);
    let x1 = if j.steps >= 0 { ONE.wrapping_sub(f) } else { f };
    let pos1 = if d > SLOW_D1 {
        t.recip.first(x1, su)
    } else {
        first_q16(x1, d, su)
    };
    let off = c.q16(j.at);
    let new_dir: i8 = if j.steps > 0 { 1 } else { -1 };
    // Last placed step relative to the base; one long ago (or a wrapped
    // number) is "never".
    let prev = if t.placed {
        let r = t.last.wrapping_sub(c.base_slot) as i32;
        if r < c.s.wrapping_mul(-2) { NEVER } else { r }
    } else {
        NEVER
    };
    // The common case: same direction, not late, steps naturally at least
    // `gap` apart (inc >= gap slots: below S / gap steps per tick), the
    // first one at least `gap` after the last placed step and the last one
    // inside the window (`pos1 + (n - 1) inc` below S slots) and the ring.
    // Then the clamps of `place_slow` (spacing max, room min, window end)
    // are all no-ops: the output is the same, without them per step.
    // `inc < 2^24` (or one step) keeps `(n - 1) inc` in 32 bits.
    let inc = t.inc;
    #[cfg(test)]
    let fast_ok = !tests::force_slow();
    #[cfg(not(test))]
    let fast_ok = true;
    if fast_ok
        && t.dir == new_dir
        && off >= c.earliest_q16
        && inc >= c.gap_q16
        && (n == 1 || inc < 1 << 24)
    {
        let last = pos1.wrapping_add(n.wrapping_sub(1).wrapping_mul(inc));
        // off >= earliest >= 0: unsigned positions below 2^31.
        let p1 = (off as u32).wrapping_add(pos1);
        let pn = (off as u32).wrapping_add(last);
        let kn = (pn >> SLOT_BITS) as i32;
        if last < c.s_q16 && (p1 >> SLOT_BITS) as i32 >= prev.wrapping_add(c.gap) && kn <= c.limit {
            if n == 1 {
                // One step (most samples at printing speeds): its frame by
                // at most a few compares.
                let mut k = kn as u32;
                let mut fr = c.base;
                while k >= su {
                    k = k.wrapping_sub(su);
                    fr = fr.wrapping_add(1);
                }
                if let Some(frame) = table.frame(fr) {
                    put_or_tail(frame, fr, k as usize, b.step, c.cap, t, stats);
                }
            } else {
                place_fast(table, c, p1, inc, pn, b.step, t, stats);
            }
            t.last = c.base_slot.wrapping_add(kn as u32);
            t.placed = true;
            return;
        }
    }
    place_slow(table, c, stats, t, b, j, off, pos1, prev, new_dir);
}

/// The common case of several steps (see [`place`]): per step the word
/// OR (and the bitmap bit and count for a new event), the end test, the
/// crossing add. `p`: the first crossing, `pend` the last, Q.16 slots from
/// the base; positions are kept relative to the current frame (one
/// subtraction per frame boundary).
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn place_fast<const R: usize, const S: usize, const T: usize, const DP: usize>(
    table: &Table<R, S, T, DP>,
    c: &Fill,
    mut p: u32,
    inc: u32,
    mut pend: u32,
    mask: u32,
    t: &mut Track,
    stats: &mut Stats,
) {
    let s_q16 = c.s_q16;
    let mut f = c.base;
    // At most R frames (positions are below `limit`).
    for _ in 0..R {
        let Some(fr) = table.frame(f) else { return };
        while p < s_q16 {
            put_or_tail(fr, f, (p >> SLOT_BITS) as usize, mask, c.cap, t, stats);
            if p >= pend {
                return;
            }
            p = p.wrapping_add(inc);
        }
        p = p.wrapping_sub(s_q16);
        pend = pend.wrapping_sub(s_q16);
        f = f.wrapping_add(1);
    }
}

/// One step of a motor into `slot` of frame `fr` (absolute), or into that
/// frame's tail when the frame holds its budget of events.
#[inline(always)]
fn put_or_tail<const S: usize, const T: usize, const DP: usize>(
    frame: &Frame<S, T, DP>,
    fr: u32,
    slot: usize,
    mask: u32,
    cap: u32,
    t: &mut Track,
    stats: &mut Stats,
) {
    if !frame.put(slot, mask, cap) {
        budget_tail(frame, fr, mask, t, stats);
    }
}

/// The event budget is spent: the step goes to the frame's tail (searching
/// from this motor's last tail round in the frame), or is lost when the
/// tail is full.
#[inline(never)]
fn budget_tail<const S: usize, const T: usize, const DP: usize>(
    frame: &Frame<S, T, DP>,
    fr: u32,
    mask: u32,
    t: &mut Track,
    stats: &mut Stats,
) {
    let from = if t.tail_frame == fr {
        usize::from(t.tail_next)
    } else {
        0
    };
    match frame.push_tail_from(mask, from) {
        Some(r) => {
            t.tail_frame = fr;
            t.tail_next = r.wrapping_add(1).min(255) as u8;
            stats.merged = stats.merged.wrapping_add(1);
            stats.tail = stats.tail.wrapping_add(1);
        }
        None => stats.lost = stats.lost.wrapping_add(1),
    }
}

/// Every other case of [`place`]: a reversal (DIR at the next frame start,
/// the first new step at slot 1 or later), a late window (nothing before
/// `earliest`), too little room at `gap` (coarse: one slot apart), a
/// window cut by the ring, the burst tail. Out of line.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn place_slow<const R: usize, const S: usize, const T: usize, const DP: usize>(
    table: &Table<R, S, T, DP>,
    c: &Fill,
    stats: &mut Stats,
    t: &mut Track,
    b: &MotorBits,
    j: &Job,
    off: i32,
    pos1: u32,
    prev0: i32,
    new_dir: i8,
) {
    let n = j.steps.unsigned_abs();
    let s = c.s;
    let gap = c.gap;
    let w_lo = off >> SLOT_BITS;
    let w_hi = off.saturating_add((s << SLOT_BITS).saturating_sub(1)) >> SLOT_BITS;
    let mut lo = w_lo.max(prev0.saturating_add(gap)).max(c.earliest);
    if w_lo < c.earliest {
        stats.late_fills = stats.late_fills.wrapping_add(1);
    }
    let reversing = t.dir != new_dir;
    if reversing && prev0 != NEVER {
        // DIR changes at the frame boundary after the last old step
        // (DIR hold: that step's edge is at least one slot earlier), and
        // the first new step is at least one slot after the boundary (DIR
        // setup).
        let (fo, _) = split(prev0, s);
        let next_frame = (fo as i32).saturating_add(1).saturating_mul(s);
        lo = lo.max(next_frame.saturating_add(1));
    }
    // The window's last slot, or further when the clamps pushed `lo` past
    // it (a reversal waits for the next frame boundary): room for every
    // step after `lo`.
    let hi = if lo > w_hi {
        lo.saturating_add(n.saturating_sub(1) as i32)
    } else {
        w_hi
    };
    if hi > c.limit {
        // A lagging player left too few frames: the window is cut (counts
        // stay exact; placement is compressed).
        stats.clamped = stats.clamped.wrapping_add(1);
    }
    let mut hi = hi.min(c.limit);
    let room = hi.saturating_sub(lo).saturating_add(1).max(0) as u32;
    // Precise at `gap`, else packed one slot apart, else a tail.
    let need_gap = n.saturating_sub(1).wrapping_mul(gap as u32).wrapping_add(1);
    let (step_gap, fits) = if need_gap <= room {
        (gap, n)
    } else if n <= room {
        stats.coarse = stats.coarse.wrapping_add(1);
        (1, n)
    } else {
        stats.coarse = stats.coarse.wrapping_add(1);
        (1, room)
    };
    let mut prev = NEVER;
    let mut i = 0u32;
    let mut first_frame = None;
    let mut cap = hi.wrapping_sub((fits.wrapping_sub(1) as i32).wrapping_mul(step_gap));
    let mut f = 0u32;
    let mut fstart = 0i32;
    let mut pos = pos1;
    let su = s as u32;
    let end = su << SLOT_BITS;
    while i < fits {
        let p = pos.min(end);
        pos = pos.saturating_add(t.inc);
        let ideal = off.wrapping_add(p as i32) >> SLOT_BITS;
        let mut k = ideal.max(prev.wrapping_add(step_gap)).max(lo).max(0);
        while k >= fstart.wrapping_add(s) {
            fstart = fstart.wrapping_add(s);
            f = f.wrapping_add(1);
        }
        k = k.min(cap);
        cap = cap.wrapping_add(step_gap);
        if i == 0 && reversing && k == fstart {
            // DIR setup: never in a frame's first slot.
            k = k.wrapping_add(1);
            let rest = (fits.wrapping_sub(1) as i32).wrapping_mul(step_gap);
            hi = hi.max(k.wrapping_add(rest)).min(c.limit);
            cap = hi.wrapping_sub(rest).wrapping_add(step_gap);
        }
        while k >= fstart.wrapping_add(s) {
            fstart = fstart.wrapping_add(s);
            f = f.wrapping_add(1);
        }
        while k < fstart && f > 0 {
            fstart = fstart.wrapping_sub(s);
            f = f.wrapping_sub(1);
        }
        if k <= prev || k > c.limit {
            // The clamps left no slot for this step (the DIR-setup shift in
            // a window filled to the last slot, a cut window): it and the
            // rest go to the tail, never onto this motor's previous slot.
            break;
        }
        if k > ideal && ideal < c.earliest {
            stats.late_steps = stats.late_steps.wrapping_add(1);
        }
        let fr = c.base.wrapping_add(f);
        if first_frame.is_none() {
            first_frame = Some(fr);
        }
        if let Some(frame) = table.frame(fr) {
            put_or_tail(
                frame,
                fr,
                k.wrapping_sub(fstart) as usize,
                b.step,
                c.cap,
                t,
                stats,
            );
        }
        prev = k;
        i = i.wrapping_add(1);
    }
    // Whatever did not fit: burst tail of the last frame used, after the
    // rounds it already holds.
    let tail = n.saturating_sub(i);
    if tail > 0 {
        let k = if prev == NEVER { hi } else { prev };
        let fr = c.base.wrapping_add(split(k, s).0);
        if first_frame.is_none() {
            first_frame = Some(fr);
        }
        if let Some(frame) = table.frame(fr) {
            for _ in 0..tail {
                if frame.push_tail(b.step) {
                    stats.tail = stats.tail.wrapping_add(1);
                } else {
                    stats.lost = stats.lost.wrapping_add(1);
                }
            }
        }
        prev = prev.max(k);
    }
    if reversing
        && let Some(fr) = first_frame
        && let Some(d) = table
            .frame(fr)
            .and_then(|x| x.dir.get(usize::from(b.dir_port)))
    {
        {
            let v = d.load(Ordering::Relaxed);
            d.store(
                v | if new_dir > 0 { b.dir_fwd } else { b.dir_rev },
                Ordering::Relaxed,
            );
        }
    }
    t.dir = new_dir;
    t.last = c.base_slot.wrapping_add(prev as u32);
    t.placed = true;
}

/// What the player found at a frame start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameStart<const DP: usize> {
    /// Device tick of the frame start.
    pub start: u32,
    /// DIR words per port to write before the first step (0: none).
    pub dir: [u32; DP],
}

/// One step event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    /// Slot in the frame.
    pub slot: u16,
    /// STEP active word (write, wait the pulse width, write it with halves
    /// swapped).
    pub set: u32,
    /// Device tick the event is due: the frame start plus the slot's
    /// offset, but never earlier than one slot after this frame's DIR
    /// write (DIR setup holds even when the player runs late). An event
    /// whose `due` has passed fires at once.
    pub due: u32,
}

/// The event interrupt's side: plays sealed frames in order, consuming
/// (clearing) them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Player {
    frame: u32,
    /// Device ticks per slot.
    slot_ticks: u32,
    /// Frame start of the current frame.
    start: u32,
    /// No event before this tick (DIR setup), when `hold_on`.
    hold: u32,
    hold_on: bool,
    /// Next slot to search from in the current frame.
    cursor: u16,
    /// Next tail round.
    tail: u16,
    started: bool,
    /// Frames found not ready at their start (late fill waits).
    pub waits: u32,
}

impl Player {
    /// A player starting at absolute frame `frame` on a grid of
    /// `slot_ticks` device ticks per slot.
    pub const fn new(frame: u32, slot_ticks: u32) -> Self {
        Self {
            frame,
            slot_ticks,
            start: 0,
            hold: 0,
            hold_on: false,
            cursor: 0,
            tail: 0,
            started: false,
            waits: 0,
        }
    }

    /// Absolute number of the current frame.
    pub const fn frame(&self) -> u32 {
        self.frame
    }

    /// Start tick of the frame begun last.
    pub const fn start(&self) -> u32 {
        self.start
    }

    /// The started frame still has tail rounds to play.
    #[inline(always)]
    pub fn tail_left<const R: usize, const S: usize, const T: usize, const DP: usize>(
        &self,
        table: &Table<R, S, T, DP>,
    ) -> bool {
        table
            .frame(self.frame)
            .is_some_and(|f| u32::from(self.tail) < f.tail_len.load(Ordering::Relaxed))
    }

    /// Start the current frame: `None` while it is not sealed (the caller
    /// retries when kicked; nothing is skipped). Publishes the frame as
    /// playing. `now`: the device tick at which the caller writes the
    /// returned DIR words (right after this call); the frame's events are
    /// then due no earlier than one slot later.
    pub fn begin<const R: usize, const S: usize, const T: usize, const DP: usize>(
        &mut self,
        table: &Table<R, S, T, DP>,
        now: u32,
    ) -> Option<FrameStart<DP>> {
        table.playing.store(self.frame, Ordering::Release);
        let f = table.frame(self.frame)?;
        if f.ready.load(Ordering::Acquire) == 0 {
            if !self.started {
                self.waits = self.waits.wrapping_add(1);
                self.started = true;
            }
            return None;
        }
        self.started = true;
        self.cursor = 0;
        self.tail = 0;
        let mut dir = [0u32; DP];
        let mut any = 0u32;
        for (d, s) in dir.iter_mut().zip(f.dir.iter()) {
            *d = s.load(Ordering::Relaxed);
            any |= *d;
            s.store(0, Ordering::Relaxed);
        }
        self.start = f.start.load(Ordering::Relaxed);
        self.hold_on = any != 0;
        self.hold = now.wrapping_add(self.slot_ticks);
        Some(FrameStart {
            start: self.start,
            dir,
        })
    }

    /// The next event of the started frame at or after the cursor, taken
    /// (word and bitmap bit cleared). `None`: no slot event left (then
    /// [`Player::tail`], then [`Player::end`]).
    pub fn next<const R: usize, const S: usize, const T: usize, const DP: usize>(
        &mut self,
        table: &Table<R, S, T, DP>,
    ) -> Option<Event> {
        let f = table.frame(self.frame)?;
        let mut w = usize::from(self.cursor) / 32;
        while let Some(m) = f.map.get(w) {
            let lowmask = if w == usize::from(self.cursor) / 32 {
                !0u32 << (u32::from(self.cursor) % 32)
            } else {
                !0
            };
            let bits = m.load(Ordering::Relaxed) & lowmask;
            if bits != 0 {
                let b = lowest_bit_index(bits);
                let slot = w.wrapping_mul(32).wrapping_add(b as usize);
                m.store(m.load(Ordering::Relaxed) & !(1 << b), Ordering::Relaxed);
                let set = f.set.get(slot).map_or(0, |x| {
                    let v = x.load(Ordering::Relaxed);
                    x.store(0, Ordering::Relaxed);
                    v
                });
                self.cursor = slot.wrapping_add(1) as u16;
                let mut due = self
                    .start
                    .wrapping_add((slot as u32).wrapping_mul(self.slot_ticks));
                if self.hold_on && (self.hold.wrapping_sub(due) as i32) > 0 {
                    due = self.hold;
                }
                return Some(Event {
                    slot: slot as u16,
                    set,
                    due,
                });
            }
            w = w.wrapping_add(1);
        }
        self.cursor = MAX_SLOTS as u16;
        None
    }

    /// The next burst-tail round of the frame (played back to back after
    /// the last slot event), taken.
    pub fn tail<const R: usize, const S: usize, const T: usize, const DP: usize>(
        &mut self,
        table: &Table<R, S, T, DP>,
    ) -> Option<u32> {
        let f = table.frame(self.frame)?;
        let n = f.tail_len.load(Ordering::Relaxed);
        if u32::from(self.tail) >= n {
            return None;
        }
        let w = f.tail.get(usize::from(self.tail)).map_or(0, |x| {
            let v = x.load(Ordering::Relaxed);
            x.store(0, Ordering::Relaxed);
            v
        });
        self.tail = self.tail.wrapping_add(1);
        Some(w)
    }

    /// Pass up to `max` consecutive sealed idle frames from the current
    /// one (not started): per frame one load of its ready word and one
    /// store; `playing` is published once at the end. Returns the frames
    /// passed. An idle frame holds nothing (its counters are zero and its
    /// DIR words were never set), so there is nothing to clear.
    #[inline(always)]
    pub fn pass_idle<const R: usize, const S: usize, const T: usize, const DP: usize>(
        &mut self,
        table: &Table<R, S, T, DP>,
        max: u32,
    ) -> u32 {
        let mut n = 0u32;
        while n < max {
            let Some(f) = table.frame(self.frame) else {
                break;
            };
            if f.ready.load(Ordering::Acquire) != READY_IDLE {
                break;
            }
            f.ready.store(0, Ordering::Release);
            self.frame = self.frame.wrapping_add(1);
            n = n.wrapping_add(1);
        }
        if n != 0 {
            self.cursor = 0;
            self.tail = 0;
            self.started = false;
            table.playing.store(self.frame, Ordering::Release);
        }
        n
    }

    /// The frame is done: clear its flag and counters, move to the next.
    pub fn end<const R: usize, const S: usize, const T: usize, const DP: usize>(
        &mut self,
        table: &Table<R, S, T, DP>,
    ) {
        if let Some(f) = table.frame(self.frame) {
            f.tail_len.store(0, Ordering::Relaxed);
            f.events.store(0, Ordering::Relaxed);
            f.ready.store(0, Ordering::Release);
        }
        self.frame = self.frame.wrapping_add(1);
        self.cursor = 0;
        self.tail = 0;
        self.started = false;
        table.playing.store(self.frame, Ordering::Release);
    }
}

#[cfg(test)]
#[path = "step_time_tests.rs"]
mod tests;
