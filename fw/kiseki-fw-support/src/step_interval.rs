// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Precisely timed step output by per-motor step intervals
//! (`docs/motion.md`
//! "Step output"; mechanism DECIDED by the user on 2026-11-29, replacing
//! the slot table of rounds A and B).
//!
//! The evaluator's sample (`kiseki-motion-eval`) stays the truth: how many
//! steps a sample carries is its whole-step delta, exactly as for the burst
//! output. This module only decides *when* inside the sample's window each
//! of those steps goes. Nothing here is bit-exact with the host and nothing
//! here is on the wire.
//!
//! Along the chord of one sample the `n` steps are equally spaced: the
//! first at `u_1` (the crossing convention below), the others `1 / |d1|`
//! motion ticks apart. So one sample with steps is one small [`Entry`]
//! (first step time, interval, count with direction, window end), pushed
//! by the motion tick ([`Filler::push`], O(1) per motor and sample, no
//! per-step work) into that motor's own queue in [`Queues`] (a few entries,
//! one writer each side). The step event interrupt ([`Player::service`])
//! emits them: per event it raises the STEP bit of every motor due within
//! [`PlayTiming::group`] in one write, holds the pulse, lowers it, advances
//! each pulsed motor by its interval (Q.16 device ticks) and, at the end of
//! an entry, takes the motor's next one; then it arms the compare for the
//! earliest motor. A motor with nothing to play costs the handler nothing.
//!
//! Pieces, all `no_std`, no allocation, no panics:
//!
//! * [`Chord`], [`Recip`]: the sample's start fraction and increment in
//!   Q.24, and the reciprocal `1 / d1` maintained incrementally (kept,
//!   one Newton step, a division reseed; below `d1 = 2^-8` step per tick a
//!   division per sample, at most one step there).
//! * [`Entry`], [`Queues`]: the per-motor queues of [`QUEUE`] entries
//!   (load/store atomics only) and the handler's idle word.
//! * [`Filler`]: the motion tick's side.
//! * [`Player`]: the event interrupt's side, against the small [`StepIo`]
//!   trait (counter, compare, BSRR words), so host tests and the simulator
//!   run the same code on a virtual counter.
//! * [`IntervalCost`], [`Limits`]: the advertised limit from the handler's
//!   and the tick's cost.
//!
//! **Crossing convention** (pinned by tests against `Evaluator`): the
//! evaluator's whole-step position is `floor(p)`. Moving forward from
//! `p = w + f`, step `i` (1-based) happens when the chord reaches `w + i`:
//! `u_i = (i - f) / d1`. Moving backward, step `i` happens as soon as the
//! chord drops below `w - (i - 1)`: `u_i = (i - 1 + f) / |d1|`; from an
//! integer position (`f = 0`) the first backward step is at `u = 0`. Step
//! `i` of the sample at instant `at` is due at `at + u_i T` (`T` the motion
//! tick in device ticks; [`LEAD_TICKS`] ahead of the motion tick that
//! evaluates it).
//!
//! **Rules the handler keeps** ([`PlayTiming`]): STEP high at least `high`
//! and low at least `low` device ticks; a motor's consecutive steps at
//! least `min_period` apart, across entries too (a late step pushes the
//! next, never drops it); DIR written at least `dir_hold` after that
//! motor's last STEP edge and at least `dir_setup` before its next (a DIR
//! change is its own event, so a reversal costs one more entry). Every
//! queued step is emitted exactly once; a step after its window end is
//! counted late ([`PlayStats::late_steps`]), never lost.
//!
//! **Step time.** The handler arms the compare [`PlayTiming::lead`]
//! before an action ([`PlayTiming::lead_kick`] when the filler arms it for
//! an idle motor) and, by whatever path it reaches the action (a compare
//! entry, the next event inside the same run), spins to the action's
//! exact device tick and then writes the pin: every step is written at
//! its time plus the same few cycles, unless the entry itself comes later
//! than the lead (a PRIMASK section in thread mode). The leads are
//! calibration constants (the bench's step-lateness histogram).
//!
//! **Arming** (one handler entry per step event). The filler and the
//! handler share the queues, the idle word, the kick word and the armed
//! instant. The handler runs at a higher priority than the motion tick
//! (G0: TIM2 level 0, SysTick level 1), so each handler run is atomic as
//! seen from the filler; it stores the idle word and the armed instant at
//! the end of every run. The filler pushes the entry (the tail index
//! store publishes it), then reads the idle word:
//!
//! * motor busy: the handler takes the entry when the motor's current
//!   one ends (that end is armed already). A run between the push and the
//!   read can only have made it busier or idle-after-taking; either way
//!   the entry is taken or seen below.
//! * motor idle: the filler bumps the kick word (the next run takes
//!   idle motors' entries) and owes an [`Arm`] at `first - lead_kick` (less
//!   the DIR setup on a reversal). At the end of the tick
//!   ([`Filler::tick_end`]) the board calls [`Queues::arm_idle`] with the
//!   handler held off (G0: a PRIMASK section of about 20 instructions):
//!   if none of those motors is idle any more a run took them and armed
//!   for them; else the compare is written when nothing earlier is armed,
//!   and an instant already past pends the interrupt. A run between the
//!   push and the arm that took the entry (an earlier kick) leaves at
//!   most one early, empty entry; none can be lost, because the handler's
//!   own next instant is in its state and every entry re-arms it.
//!
//! **Remembered instants and idle time.** The handler keeps per motor the
//! device tick of its last STEP set (`Mot::last`), for the spacing and
//! DIR rules across entries. Device ticks wrap every 2^32 ticks (537 s at
//! 8 MHz), and the handler cannot age the value itself: it does not run
//! while the motor has nothing to play. So the filler ages it from the
//! motion tick, which runs anyway ([`Filler::tick_end`], every tick, idle
//! ones too): a motor that queued nothing for [`QUIET`] = 2^29 device
//! ticks has its epoch bumped, and the handler forgets its last step when
//! it starts that motor again (`Player::refill`; `Player::take` keeps the
//! 2^30-tick window on the value itself). The window misjudges a gap only
//! above 3 * 2^30 ticks (a smaller one it drops or keeps correctly), and
//! such a gap contains at least five whole quiet windows (a window is
//! `QUIET` plus one tick), so the epoch is bumped; a kept instant is at
//! most 2 * (`QUIET` + one tick) old, which the window itself already
//! calls stale. This holds while tick ends come much closer together than
//! `QUIET` (SysTick never stops). Without this, an idle of 2^32 - 2^30 to
//! 2^32 ticks left the stale instant looking up to 2^30 ticks ahead and
//! held the next move back by that much (K-808; the same bug as the ring
//! merger's, K-802). It is per motor: a motor idle that long while others
//! keep stepping has the same stale instant.

use core::sync::atomic::{AtomicU8, AtomicU32, Ordering};

/// Fixed-point bits of [`Chord`] and of the reciprocal (Q.24).
pub const CHORD_BITS: u32 = 24;
const ONE: u32 = 1 << CHORD_BITS;
/// Evaluation lead of a timed back end, in motion ticks: samples are
/// evaluated this many motion ticks before their instant. Two: the window
/// of a sample evaluated in a punctual tick starts one to two periods
/// ahead, so a motion tick entered up to one period late (seen: about
/// 50 us of 100 at 10 kHz in bad cases; the G0 now ticks at 5 kHz, 200
/// us) still queues its entries before their first step is due.
pub const LEAD_TICKS: u32 = 2;
/// Most motors a [`Filler`] / [`Player`] serves (the idle word's bits).
pub const MAX_MOTORS: usize = 8;
/// Device ticks of quiet after which the filler bumps a motor's epoch
/// ([`Filler::tick_end`]) and the handler forgets its last step
/// (`Player::refill`): 2^29, 67 s at 8 MHz. Half the handler's freshness
/// window, so a gap the window misjudges (above 3 * 2^30 ticks) always
/// contains whole quiet windows (K-808).
pub const QUIET: u32 = 1 << 29;
/// Entries per motor queue (a power of two). In steady state a motor has
/// the entry being played (taken out of the queue) and up to
/// [`LEAD_TICKS`] queued; four leaves two more for a handler held off for
/// two further motion ticks (400 us at the G0's 5 kHz, far beyond any
/// critical section) before [`Filler`] holds one back
/// ([`FillStats::held`]).
pub const QUEUE: usize = 4;
const _: () = assert!(QUEUE.is_power_of_two() && QUEUE as u32 > LEAD_TICKS);
const QMASK: u32 = (QUEUE as u32).wrapping_sub(1);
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

    /// [`Chord::from_q55`] for a first difference within the evaluator's
    /// `D1_LIMIT` (`|d1| <= 127 * 2^55`, which `kiseki_motion_eval`
    /// enforces on every segment it loads): the same chord without the
    /// clamp's 64-bit compares (tested against it over that range). The
    /// evaluator checks the bound for the whole segment, not only at load;
    /// outside it the casts would wrap.
    #[inline(always)]
    pub const fn from_q55_in_limit(frac: i64, d1: i64) -> Self {
        Self {
            frac: ((frac as u64) >> 31) as u32 & (ONE - 1),
            d1: (d1 >> 31) as i32,
        }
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

/// Below this `|d1|` (Q.24, 2^-8 step per tick) the slow path: a 16-step
/// shift-and-subtract quotient per sample (at most one step per sample
/// there).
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
        // crossing exactly on an integer speed's grid is not placed
        // early.
        self.r = seed(md);
        RecipKind::Reseed
    }

    /// Q.16 device ticks per step for a motion tick of `t` device ticks
    /// (`t <= 2^14`): `t 2^40 / d = t r / 2^(e - 8)`. Only meaningful with
    /// two or more steps per sample, which needs `d >= 2^24` (one step per
    /// tick), i.e. `e >= 9`; below that `u32::MAX` (one step: no interval).
    /// `t r < 2^14 R_MAX < 2^32`.
    #[inline(always)]
    pub fn interval(&self, t: u32) -> u32 {
        if self.e <= 8 {
            u32::MAX
        } else {
            t.wrapping_mul(self.r) >> self.e.wrapping_sub(8).min(31)
        }
    }

    /// The first crossing as a Q.16 fraction of the motion tick, for a
    /// distance `x1 <= 2^24` (Q.24 steps) to it: `x1 2^16 / d = (x1 r) /
    /// 2^(16 + e)`, with `x1 r` from two 32-bit multiplies (split at bit
    /// 10); each truncation rounded up (with the reciprocal's rounding, a
    /// crossing exactly on an integer speed's grid is not placed early).
    /// Error about one Q.16 unit (2^-16 tick).
    #[inline(always)]
    pub fn first(&self, x1: u32) -> u32 {
        let hi = (x1 >> 10).wrapping_mul(self.r);
        let lo = (x1 & 1023).wrapping_mul(self.r);
        // q = x1 r / 2^10 < 2^32.
        let q = hi.wrapping_add(lo.wrapping_add(1023) >> 10);
        let sh = self.e.wrapping_sub(1).min(31);
        (q.wrapping_add(127) >> 7).wrapping_add((1u32 << sh).wrapping_sub(1)) >> sh
    }
}

/// Seeds of the reseed: `2^32 / m` at the middle of each of 64 bins of
/// the mantissa `2^15 <= md < 2^16` (bin `(md >> 9) - 64`): relative error
/// at most 2^-7.
#[allow(clippy::indexing_slicing)]
const SEEDS: [u32; 64] = {
    let mut t = [0u32; 64];
    let mut k = 0;
    while k < 64 {
        let mid = ((k as u64 + 64) << 9) + 256;
        t[k] = ((1u64 << 32) / mid) as u32;
        k += 1;
    }
    t
};

/// `ceil(2^32 / md)` for a mantissa `2^15 <= md < 2^16` without a
/// division (the M0+ has none; `__aeabi_uidiv` costs a few hundred
/// cycles): a table seed, two Newton steps (2^-7 -> 2^-14 -> rounding),
/// then the exact ceiling by stepping the residual (at most a few units;
/// bounded, a division only if that ever fails). The result is the same
/// as `u32::MAX / md + 1`.
#[inline(always)]
fn seed(md: u32) -> u32 {
    let k = ((md >> 9) as usize).wrapping_sub(64) & 63;
    let mut r = SEEDS.get(k).copied().unwrap_or(1 << 16);
    for _ in 0..2 {
        // r md - 2^32 (wraps to the signed residual, |err| < 2^26).
        let err = md.wrapping_mul(r) as i32;
        let c = (r as i32).wrapping_mul(err >> 13) >> 19;
        r = (r as i32).wrapping_sub(c) as u32;
    }
    let mut err = md.wrapping_mul(r) as i32;
    let m = md as i32;
    for _ in 0..8 {
        if err < 0 {
            r = r.wrapping_add(1);
            err = err.wrapping_add(m);
        } else if err >= m {
            r = r.wrapping_sub(1);
            err = err.wrapping_sub(m);
        } else {
            return r;
        }
    }
    seed_div(md)
}

#[cold]
#[inline(never)]
fn seed_div(md: u32) -> u32 {
    (u32::MAX.checked_div(md).unwrap_or(0)).wrapping_add(1)
}

/// The slow path's first crossing (Q.16 fraction of the tick), below
/// [`SLOW_D1`] (at most one step per sample there): `min(x1 2^16 / d,
/// 2^16)`, the quotient truncated as a division would, without a division
/// helper (on the Cortex-M0+ that would be the 64-bit `__aeabi_uldivmod`).
/// At or past the tick's end (`x1 >= d`, also `d = 0`) it is 2^16;
/// otherwise the quotient is below 2^16 and 16 steps of shift and subtract
/// give it exactly (the remainder stays below `2 d`, below 2^32 for any
/// `|d1|` of a [`Chord`]). Bounded: 16 passes, a few cycles each.
#[cold]
#[inline(never)]
fn first_slow(x1: u32, d: u32) -> u32 {
    if x1 >= d {
        return 1 << 16;
    }
    let (mut rem, mut q) = (x1, 0u32);
    for _ in 0..16 {
        rem <<= 1;
        q <<= 1;
        if rem >= d {
            rem = rem.wrapping_sub(d);
            q |= 1;
        }
    }
    q
}

// ------------------------------------------------------------ entries

/// One sample's steps for one motor: the handler emits `|steps|` steps,
/// the first at `first + frac / 2^16`, then every `interval / 2^16` device
/// ticks (rules of [`PlayTiming`] applied on top).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    /// Device tick of the first step (integer part, absolute, wrapping).
    pub first: u32,
    /// Q.16 device ticks between steps (`u32::MAX` with one step).
    pub interval: u32,
    /// End of the sample's window (device tick): a step emitted after it
    /// counts late.
    pub end: u32,
    /// Steps, sign = direction (positive: forward), never 0.
    pub steps: i16,
    /// Fraction of the first step's time, Q.16 device ticks.
    pub frac: u16,
}

impl Entry {
    #[inline(always)]
    fn word3(&self) -> u32 {
        u32::from(self.steps as u16) | (u32::from(self.frac) << 16)
    }
}

/// The per-motor entry queues and the handler's idle word: `M` rings of
/// [`QUEUE`] entries, one producer (the motion tick, [`Filler`]) and one
/// consumer (the event interrupt, [`Player`]) each, load/store atomics only
/// (Release on the publishing index store, Acquire on the other side's
/// index), so correct on the Cortex-M0+.
#[repr(C)]
pub struct Queues<const M: usize> {
    /// Bit `i`: the handler has nothing to play for motor `i` (written by
    /// the handler only, last in a run).
    idle: AtomicU32,
    /// Bumped by the producer after queueing for an idle motor (before it
    /// pends the interrupt): the handler looks into idle motors' queues
    /// only when this changed, so a compare entry costs no queue reads.
    kick: AtomicU32,
    /// The compare instant last armed (handler, or [`Queues::arm_idle`]),
    /// valid while `armed_on` is 1. Each is written only by a context the
    /// other cannot interrupt meanwhile (module doc "Arming").
    armed_at: AtomicU32,
    armed_on: AtomicU32,
    /// Entries taken (consumer), free running.
    head: [AtomicU32; M],
    /// Entries pushed (producer), free running.
    tail: [AtomicU32; M],
    /// Quiet checkpoints, free running: bumped with any of `epoch`, so
    /// the consumer reads one word per refill and the per-motor epochs
    /// only when it changed (once per [`QUIET`] ticks at most).
    epoch_any: AtomicU32,
    /// Per-motor quiet epoch, free running: the producer bumps motor
    /// `i`'s when it has queued nothing for [`QUIET`] device ticks
    /// ([`Filler::tick_end`]), and the consumer forgets that motor's
    /// remembered last step when it changes ([`Player::refill`], K-808).
    /// Written by the producer only, read by the consumer only (a store
    /// and a load: no read-modify-write, so it holds on the Cortex-M0+).
    epoch: [AtomicU32; M],
    /// The entries (`repr(C)`, words last: the scalars above sit at small
    /// offsets, one load each on the Cortex-M0+).
    words: [[[AtomicU32; 4]; QUEUE]; M],
}

impl<const M: usize> Default for Queues<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const M: usize> Queues<M> {
    /// Empty, every motor idle (const: a `static`).
    pub const fn new() -> Self {
        const { assert!(M <= MAX_MOTORS) };
        Self {
            idle: AtomicU32::new(all_bits(M)),
            kick: AtomicU32::new(0),
            armed_at: AtomicU32::new(0),
            armed_on: AtomicU32::new(0),
            head: [const { AtomicU32::new(0) }; M],
            tail: [const { AtomicU32::new(0) }; M],
            epoch_any: AtomicU32::new(0),
            epoch: [const { AtomicU32::new(0) }; M],
            words: [const { [const { [const { AtomicU32::new(0) }; 4] }; QUEUE] }; M],
        }
    }

    /// Entries queued for motor `i`.
    #[inline(always)]
    pub fn len(&self, i: usize) -> u32 {
        let (Some(h), Some(t)) = (self.head.get(i), self.tail.get(i)) else {
            return 0;
        };
        t.load(Ordering::Relaxed)
            .wrapping_sub(h.load(Ordering::Acquire))
    }

    /// Nothing queued for motor `i`.
    pub fn is_empty(&self, i: usize) -> bool {
        self.len(i) == 0
    }

    /// The handler's idle word.
    #[inline(always)]
    pub fn idle(&self) -> u32 {
        self.idle.load(Ordering::Relaxed)
    }

    /// The compare instant armed, if any (handler or filler).
    pub fn armed(&self) -> Option<u32> {
        (self.armed_on.load(Ordering::Relaxed) != 0).then(|| self.armed_at.load(Ordering::Relaxed))
    }

    /// The filler's [`Arm`] ([`Filler::tick_end`]): program the compare
    /// for `a.at` unless one of the handler's is armed no later, or none of
    /// `a.motors` is idle any more (a run took them and armed for them).
    /// A few loads, one compare and the compare write.
    ///
    /// **The handler must not run during this call** (G0: inside a
    /// PRIMASK critical section, about 20 instructions; the handler only
    /// ever runs to completion, so outside the call each side sees the
    /// other's words as of a whole run or a whole call). An instant
    /// already past pends the interrupt.
    #[inline(always)]
    pub fn arm_idle<IO: StepIo>(&self, io: &mut IO, a: Arm) {
        if self.idle() & a.motors == 0 {
            return;
        }
        if self.armed_on.load(Ordering::Relaxed) != 0
            && (a.at.wrapping_sub(self.armed_at.load(Ordering::Relaxed)) as i32) >= 0
        {
            return;
        }
        io.arm(a.at);
        self.armed_at.store(a.at, Ordering::Relaxed);
        self.armed_on.store(1, Ordering::Relaxed);
        if (a.at.wrapping_sub(io.now()) as i32) <= 0 {
            io.pend();
        }
    }

    /// Producer: queue `e` for motor `i`; `false` when full (nothing
    /// written).
    #[inline(always)]
    fn push(&self, i: usize, e: &Entry) -> bool {
        self.push_len(i, e) != 0
    }

    /// [`Queues::push`] returning the entries queued after it, as seen
    /// by the producer (0: full, nothing written).
    #[inline(always)]
    fn push_len(&self, i: usize, e: &Entry) -> u32 {
        let (Some(h), Some(t), Some(w)) = (self.head.get(i), self.tail.get(i), self.words.get(i))
        else {
            return 0;
        };
        let tail = t.load(Ordering::Relaxed);
        let len = tail.wrapping_sub(h.load(Ordering::Acquire));
        if len >= QUEUE as u32 {
            return 0;
        }
        if let Some(s) = w.get((tail & QMASK) as usize) {
            let [a, b, c, d] = s;
            a.store(e.first, Ordering::Relaxed);
            b.store(e.interval, Ordering::Relaxed);
            c.store(e.end, Ordering::Relaxed);
            d.store(e.word3(), Ordering::Relaxed);
        }
        t.store(tail.wrapping_add(1), Ordering::Release);
        len.wrapping_add(1)
    }

    /// Consumer: the oldest entry of motor `i`.
    #[inline(always)]
    fn pop(&self, i: usize) -> Option<Entry> {
        let (Some(h), Some(t), Some(w)) = (self.head.get(i), self.tail.get(i), self.words.get(i))
        else {
            return None;
        };
        let head = h.load(Ordering::Relaxed);
        if t.load(Ordering::Acquire) == head {
            return None;
        }
        let s = w.get((head & QMASK) as usize)?;
        let [a, b, c, d] = s;
        let w3 = d.load(Ordering::Relaxed);
        let e = Entry {
            first: a.load(Ordering::Relaxed),
            interval: b.load(Ordering::Relaxed),
            end: c.load(Ordering::Relaxed),
            steps: w3 as u16 as i16,
            frac: (w3 >> 16) as u16,
        };
        h.store(head.wrapping_add(1), Ordering::Release);
        Some(e)
    }

    /// Consumer, the handler's path: the oldest entry of motor `i` as
    /// (first, interval, steps and fraction word), the window end not
    /// read (the handler does not use it).
    #[inline(always)]
    fn pop_play(&self, i: usize) -> Option<(u32, u32, u32)> {
        let (Some(h), Some(t), Some(w)) = (self.head.get(i), self.tail.get(i), self.words.get(i))
        else {
            return None;
        };
        let head = h.load(Ordering::Relaxed);
        if t.load(Ordering::Acquire) == head {
            return None;
        }
        let [a, b, _, d] = w.get((head & QMASK) as usize)?;
        let r = (
            a.load(Ordering::Relaxed),
            b.load(Ordering::Relaxed),
            d.load(Ordering::Relaxed),
        );
        h.store(head.wrapping_add(1), Ordering::Release);
        Some(r)
    }

    /// Consumer: the quiet checkpoints seen by the producer. One load per
    /// refill; unchanged, the per-motor epochs need not be read.
    #[inline(always)]
    fn epoch_any(&self) -> u32 {
        self.epoch_any.load(Ordering::Acquire)
    }

    /// Consumer: motor `i`'s quiet epoch (see `epoch`).
    #[inline(always)]
    fn epoch(&self, i: usize) -> u32 {
        self.epoch.get(i).map_or(0, |e| e.load(Ordering::Relaxed))
    }

    /// Producer: the motors in `quiet` have queued nothing for [`QUIET`]
    /// device ticks. A load, an add and a store each: the producer is the
    /// only writer. `epoch_any` last, with Release: the consumer reads it
    /// first, so a change it sees means every epoch below it is stored.
    #[inline(always)]
    fn bump_epochs(&self, quiet: u32) {
        for (i, e) in self.epoch.iter().enumerate() {
            if quiet & (1 << i) != 0 {
                e.store(e.load(Ordering::Relaxed).wrapping_add(1), Ordering::Relaxed);
            }
        }
        let a = &self.epoch_any;
        a.store(a.load(Ordering::Relaxed).wrapping_add(1), Ordering::Release);
    }

    /// Producer: an entry for an idle motor is queued (see `kick`).
    #[inline(always)]
    fn bump_kick(&self) {
        let k = self.kick.load(Ordering::Relaxed);
        self.kick.store(k.wrapping_add(1), Ordering::Release);
    }

    #[inline(always)]
    fn set_idle(&self, v: u32) {
        self.idle.store(v, Ordering::Relaxed);
    }
}

// ------------------------------------------------------------ filler

/// How [`Recip::update`] went, per motor sample with a new `|d1|`
/// ([`FillStats::recip`] index), and the slow path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Track {
    recip: Recip,
    /// `|d1|` the reciprocal and `interval` belong to (0: none yet).
    d: u32,
    /// Q.16 device ticks per step at `d`.
    interval: u32,
    slow: bool,
    /// Direction of the last entry handed on (queued or held; 0: none).
    dir: i8,
    /// Entries held back because the queue was full, in queue order:
    /// at most two direction runs (pushed first next time; a later entry
    /// of the last run's direction merges into it).
    held: [Option<Entry>; 2],
}

/// The filler's statistics (device-local; counters wrap).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FillStats {
    /// Entries made (motor samples with steps).
    pub entries: u32,
    /// Steps queued.
    pub steps: u32,
    /// Reciprocal kept / Newton / reseeded / slow path (per sample with a
    /// changed `|d1|`).
    pub recip: [u32; 4],
    /// Entries held back by a full queue (the handler far behind).
    pub held: u32,
    /// Entries merged into a held one (same direction; count exact, the
    /// merged steps come later, as a burst at the least period).
    pub merged: u32,
    /// Steps that could not be queued (a full queue with both held slots
    /// taken and a third direction run, i.e. the handler held off for
    /// about two direction reversals): the count would be wrong, the board
    /// latches `InternalError` ([`crate::step_interval`] callers).
    pub lost: u32,
    /// Most entries queued per motor (high-water, after a push).
    pub queue_max: [u8; MAX_MOTORS],
}

/// The compare instant the filler owes the handler for motors it queued
/// for while they were idle ([`Filler::tick_end`], then
/// [`Queues::arm_idle`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arm {
    /// Compare instant (device tick): the earliest such entry's first
    /// action less [`PlayTiming::lead_kick`].
    pub at: u32,
    /// The motors concerned (bit per motor).
    pub motors: u32,
}

/// The motion tick's side: one [`Entry`] per motor sample with steps.
#[derive(Clone, Copy, Debug)]
pub struct Filler<const M: usize> {
    /// Device ticks per motion tick.
    t: u32,
    /// [`PlayTiming::lead_kick`], [`PlayTiming::dir_setup`] and
    /// [`PlayTiming::group`].
    lead: u32,
    dir_setup: u32,
    group: u32,
    tracks: [Track; M],
    held_any: bool,
    arm: Option<Arm>,
    /// Device tick of the last [`Filler::tick_end`] (`prev_on`: one has
    /// run), and the device ticks since the last quiet checkpoint.
    prev_now: u32,
    prev_on: bool,
    quiet_for: u32,
    /// Bit per motor: an entry was made for it since that checkpoint.
    moved: u32,
    /// Statistics.
    pub stats: FillStats,
}

impl<const M: usize> Filler<M> {
    /// For a motion tick of `t` device ticks (`1..=2^14`; `None` outside)
    /// and the handler's timing (the compare lead of an idle motor).
    pub const fn new(t: u32, timing: PlayTiming) -> Option<Self> {
        if t == 0 || t > 1 << 14 || M > MAX_MOTORS {
            return None;
        }
        Some(Self {
            t,
            lead: timing.lead_kick,
            dir_setup: timing.dir_setup,
            group: timing.group,
            tracks: [Track {
                recip: Recip { r: 0, e: 0 },
                d: 0,
                interval: u32::MAX,
                slow: true,
                dir: 0,
                held: [None, None],
            }; M],
            held_any: false,
            arm: None,
            prev_now: 0,
            prev_on: false,
            quiet_for: 0,
            moved: 0,
            stats: FillStats {
                entries: 0,
                steps: 0,
                recip: [0; 4],
                held: 0,
                merged: 0,
                lost: 0,
                queue_max: [0; MAX_MOTORS],
            },
        })
    }

    /// The entry of one sample: `steps` (sign = direction, non-zero) of
    /// motor `motor` on `chord`, window starting at device tick `at`.
    #[inline(always)]
    pub fn entry(&mut self, motor: usize, steps: i32, chord: Chord, at: u32) -> Option<Entry> {
        let t = self.t;
        let tr = self.tracks.get_mut(motor)?;
        let d = chord.d1.unsigned_abs();
        if d != tr.d {
            recip_change(tr, &mut self.stats, d, t);
        }
        let f = chord.frac & (ONE - 1);
        let x1 = if steps >= 0 { ONE.wrapping_sub(f) } else { f };
        let u = if tr.slow {
            first_slow(x1, d)
        } else {
            tr.recip.first(x1).min(1 << 16)
        };
        // u <= 2^16, t <= 2^14: below 2^30.
        let off = u.wrapping_mul(t);
        let n = steps.clamp(-0x7FFF, 0x7FFF) as i16;
        Some(Entry {
            first: at.wrapping_add(off >> 16),
            interval: tr.interval,
            end: at.wrapping_add(t),
            steps: n,
            frac: off as u16,
        })
    }

    /// Queue one sample's steps (`steps` non-zero, sign = direction, at
    /// most `i16::MAX`). Returns `true` when the handler had motor `motor`
    /// idle: [`Filler::tick_end`] then owes an [`Arm`] (module doc
    /// "Arming"). O(1): no per-step work.
    #[inline(always)]
    pub fn push<const QM: usize>(
        &mut self,
        q: &Queues<QM>,
        motor: usize,
        steps: i32,
        chord: Chord,
        at: u32,
    ) -> bool {
        if steps == 0 {
            return false;
        }
        let Some(e) = self.entry(motor, steps, chord, at) else {
            self.stats.lost = self.stats.lost.wrapping_add(steps.unsigned_abs());
            return false;
        };
        // The motor is not quiet this checkpoint (`entry` bounds `motor`
        // below `M <= MAX_MOTORS`, so the shift is in range).
        self.moved |= 1 << motor;
        self.stats.entries = self.stats.entries.wrapping_add(1);
        self.stats.steps = self.stats.steps.wrapping_add(steps.unsigned_abs());
        let n = if self.held_any {
            0
        } else {
            q.push_len(motor, &e)
        };
        if n != 0 {
            self.note_len(motor, n);
            let dir: i8 = if e.steps > 0 { 1 } else { -1 };
            let rev = match self.tracks.get_mut(motor) {
                Some(tr) => {
                    let r = tr.dir != dir;
                    tr.dir = dir;
                    r
                }
                None => true,
            };
            return self.kick_if_idle(q, motor, e.first, rev);
        }
        self.queue_slow(q, motor, e, steps.unsigned_abs())
    }

    #[inline(always)]
    fn note_len(&mut self, motor: usize, n: u32) {
        let n = n as u8;
        if let Some(m) = self.stats.queue_max.get_mut(motor)
            && n > *m
        {
            *m = n;
        }
    }

    /// After a push for `motor` (entry's first step at `first`, `rev`: a
    /// DIR write comes first): if the handler has the motor idle, bump the
    /// kick word and owe an [`Arm`]; `true` then.
    #[inline(always)]
    fn kick_if_idle<const QM: usize>(
        &mut self,
        q: &Queues<QM>,
        motor: usize,
        first: u32,
        rev: bool,
    ) -> bool {
        if q.idle() & (1 << motor) == 0 {
            return false;
        }
        q.bump_kick();
        let mut at = first.wrapping_sub(self.lead);
        if rev {
            at = at.wrapping_sub(self.dir_setup).wrapping_sub(self.group);
        }
        self.arm = Some(match self.arm {
            Some(a) => Arm {
                at: if (at.wrapping_sub(a.at) as i32) < 0 {
                    at
                } else {
                    a.at
                },
                motors: a.motors | 1 << motor,
            },
            None => Arm {
                at,
                motors: 1 << motor,
            },
        });
        true
    }

    /// A full queue or a held entry (rare: the handler far behind).
    #[cold]
    #[inline(never)]
    fn queue_slow<const QM: usize>(
        &mut self,
        q: &Queues<QM>,
        motor: usize,
        e: Entry,
        n: u32,
    ) -> bool {
        let pend = self.flush_held(q);
        let dir: i8 = if e.steps > 0 { 1 } else { -1 };
        let Some(tr) = self.tracks.get_mut(motor) else {
            return pend;
        };
        let rev = tr.dir != dir;
        let len = if tr.held[0].is_none() {
            q.push_len(motor, &e)
        } else {
            0
        };
        if len != 0 {
            tr.dir = dir;
            self.note_len(motor, len);
            return self.kick_if_idle(q, motor, e.first, rev) || pend;
        }
        let same = |h: &Option<Entry>| h.is_some_and(|h| (h.steps > 0) == (e.steps > 0));
        match &mut tr.held {
            [slot @ None, _] => {
                *slot = Some(e);
                tr.dir = dir;
                self.held_any = true;
                self.stats.held = self.stats.held.wrapping_add(1);
            }
            // Merge into the last held run when it has this direction.
            [slot @ Some(_), None] | [Some(_), slot @ Some(_)] if same(slot) => {
                if let Some(h) = *slot {
                    let sum = i32::from(h.steps).wrapping_add(i32::from(e.steps));
                    if sum.unsigned_abs() <= i16::MAX as u32 {
                        // The handler is far behind: the merged steps
                        // come as a burst at the least period (interval
                        // 0).
                        *slot = Some(Entry {
                            steps: sum as i16,
                            interval: 0,
                            end: e.end,
                            ..h
                        });
                        self.stats.merged = self.stats.merged.wrapping_add(1);
                    } else {
                        self.stats.lost = self.stats.lost.wrapping_add(n);
                    }
                }
            }
            // A reversal behind one held run: its own slot.
            [Some(_), slot @ None] => {
                *slot = Some(e);
                tr.dir = dir;
                self.stats.held = self.stats.held.wrapping_add(1);
            }
            [Some(_), Some(_)] => self.stats.lost = self.stats.lost.wrapping_add(n),
        }
        pend
    }

    /// Push held entries where their queue has room again (every tick:
    /// [`Filler::tick_end`]); `true` when the handler had such a motor
    /// idle (an [`Arm`] owed; DIR assumed, so the compare comes early
    /// enough either way).
    fn flush_held<const QM: usize>(&mut self, q: &Queues<QM>) -> bool {
        let mut pend = false;
        let mut any = false;
        for i in 0..M {
            let Some(tr) = self.tracks.get_mut(i) else {
                break;
            };
            let mut pushed = None;
            while let Some(h) = tr.held[0] {
                if !q.push(i, &h) {
                    any = true;
                    break;
                }
                tr.held = [tr.held[1], None];
                if pushed.is_none() {
                    pushed = Some(h.first);
                }
            }
            if let Some(first) = pushed {
                pend |= self.kick_if_idle(q, i, first, true);
            }
        }
        self.held_any = any;
        pend
    }

    /// End of a motion tick at device tick `now`: held entries go out as
    /// soon as there is room; the compare owed for motors queued while
    /// idle, if any (the caller hands it to [`Queues::arm_idle`] with the
    /// handler held off).
    ///
    /// The board calls it on every motion tick, idle ones too: the quiet
    /// accounting below is the only thing that ages the handler's
    /// remembered last step, which the handler itself cannot age (it does
    /// not run while a motor has nothing to play, K-808). Tick ends must
    /// come much more often than [`QUIET`] (and the difference of `now`
    /// needs them closer than 2^31 ticks). It is the only caller of
    /// [`Queues::bump_epochs`], which is a load/add/store: a second writer
    /// would lose bumps and needs a critical section first.
    #[inline(always)]
    pub fn tick_end<const QM: usize>(&mut self, q: &Queues<QM>, now: u32) -> Option<Arm> {
        // Device ticks since the last tick end (the first one starts the
        // count); `now` can be the counter itself, so the difference is
        // wrapping (the difference needs ticks closer than 2^31), and the
        // guarantee needs tick ends much closer together than `QUIET`: a
        // motor that queues inside a checkpoint's window is not bumped at
        // that checkpoint, however long it was quiet before.
        let d = if self.prev_on {
            now.wrapping_sub(self.prev_now)
        } else {
            self.prev_on = true;
            0
        };
        self.prev_now = now;
        self.quiet_for = self.quiet_for.saturating_add(d);
        if self.quiet_for >= QUIET {
            self.checkpoint(q);
        }
        if self.held_any {
            self.flush_held(q);
        }
        self.arm.take()
    }

    /// A quiet checkpoint (once per [`QUIET`] device ticks at most, so
    /// cold): every motor with no entry since the last one has its epoch
    /// bumped, and the handler forgets its last step at the next entry
    /// ([`Player::take`]). A window is `QUIET` plus the tick's own
    /// delta, so a gap of exactly 2^30 need not hold a whole one; but the
    /// handler's freshness window misjudges a gap only above 3 * 2^30,
    /// which holds at least five whole windows, so such a motor is always
    /// bumped; a shorter gap is judged correctly by the window itself.
    #[cold]
    #[inline(never)]
    fn checkpoint<const QM: usize>(&mut self, q: &Queues<QM>) {
        let quiet = all_bits(M) & !self.moved;
        self.moved = 0;
        self.quiet_for = 0;
        if quiet != 0 {
            q.bump_epochs(quiet);
        }
    }

    /// Lock-out: forget held entries (the handler's side is dropped with
    /// [`Player::drop_all`]). Returns the steps forgotten.
    pub fn clear(&mut self) -> u32 {
        let mut n = 0u32;
        for tr in &mut self.tracks {
            for h in &mut tr.held {
                if let Some(h) = h.take() {
                    n = n.wrapping_add(u32::from(h.steps.unsigned_abs()));
                }
            }
            // The pins' direction is unknown to the filler after a drop:
            // the next entry arms with the DIR setup.
            tr.dir = 0;
        }
        self.held_any = false;
        self.arm = None;
        n
    }
}

/// The reciprocal and the interval for a new `|d1|` (the common cruise
/// case, the same `|d1|` as the last sample, skips this).
#[inline(never)]
fn recip_change(t: &mut Track, stats: &mut FillStats, d: u32, ticks: u32) {
    let kind = t.recip.update(d);
    t.d = d;
    t.slow = kind == RecipKind::Slow;
    t.interval = if t.slow {
        u32::MAX
    } else {
        t.recip.interval(ticks)
    };
    if let Some(x) = stats.recip.get_mut(kind as usize) {
        *x = x.wrapping_add(1);
    }
}

// ------------------------------------------------------------ player

/// A motor's output bits: BSRR words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MotorBits {
    /// STEP active word (set half for an active-high pin, reset half for
    /// active low); the inactive word is the same with halves swapped.
    /// Bench mirror bits of the same port may be included.
    pub step: u32,
    /// DIR port index (the board's DIR port table).
    pub dir_port: u8,
    /// DIR word for forward steps.
    pub dir_fwd: u32,
    /// DIR word for backward steps.
    pub dir_rev: u32,
}

/// The hardware the handler drives.
pub trait StepIo {
    /// The device tick counter (G0: TIM2 CNT).
    fn now(&self) -> u32;
    /// Wait until the counter has reached `at` (hardware: spin).
    #[inline(always)]
    fn wait_until(&mut self, at: u32) {
        while (at.wrapping_sub(self.now()) as i32) > 0 {}
    }
    /// Program the compare at device tick `at` (CCR1), then clear its flag.
    fn arm(&mut self, at: u32);
    /// The compare is not needed (flag cleared).
    fn disarm(&mut self);
    /// Pend the interrupt (an instant armed a moment too late).
    fn pend(&mut self);
    /// One BSRR write on the STEP port.
    fn step_word(&mut self, w: u32);
    /// One BSRR write on DIR port `port`.
    fn dir_word(&mut self, port: usize, w: u32);
    /// The STEP ports [`StepIo::step_port_word`] writes (indices
    /// `0..STEP_PORTS`). The precise-ring player of `W` ports refuses at
    /// compile time an I/O of fewer (`crate::step_event_ring::RingPlayer`,
    /// K-765 review finding 1): its words would land on the wrong port.
    /// Default 1, the G0's one STEP port. An I/O that declares more must
    /// implement [`StepIo::step_port_word`] and [`StepIo::settle`]
    /// itself: their defaults refuse at compile time to be used with
    /// more than one port.
    ///
    /// ```compile_fail,E0080
    /// use kiseki_fw_support::step_event_ring::{EventRing, RingPlayer, RingTiming};
    /// use kiseki_fw_support::step_interval::{STATS_FULL, SharedPlayStats, StepIo};
    /// struct OnePort; // `step_word` only: one STEP port
    /// impl StepIo for OnePort {
    ///     fn now(&self) -> u32 { 0 }
    ///     fn arm(&mut self, _: u32) {}
    ///     fn disarm(&mut self) {}
    ///     fn pend(&mut self) {}
    ///     fn step_word(&mut self, _: u32) {}
    ///     fn dir_word(&mut self, _: usize, _: u32) {}
    /// }
    /// let ring = EventRing::<16, 3>::new();
    /// let mut player = RingPlayer::<3>::new(RingTiming::for_tick(8));
    /// // Three ports' words through a one-port I/O: refused.
    /// player.service::<STATS_FULL, 16, OnePort>(&ring, &mut OnePort, &SharedPlayStats::new());
    /// ```
    const STEP_PORTS: usize = 1;
    /// One BSRR write on STEP port `port` (`0..STEP_PORTS`, the index
    /// into the board's STEP port list; the precise-ring player,
    /// `crate::step_event_ring`). Default: one STEP port (the G0), the
    /// write is [`StepIo::step_word`]'s; an I/O with
    /// [`StepIo::STEP_PORTS`] above 1 that keeps this default does not
    /// compile:
    ///
    /// ```compile_fail,E0080
    /// use kiseki_fw_support::step_event_ring::{EventRing, RingPlayer, RingTiming};
    /// use kiseki_fw_support::step_interval::{STATS_FULL, SharedPlayStats, StepIo};
    /// struct ThreePorts; // declares three ports, writes them as one
    /// impl StepIo for ThreePorts {
    ///     const STEP_PORTS: usize = 3;
    ///     fn now(&self) -> u32 { 0 }
    ///     fn arm(&mut self, _: u32) {}
    ///     fn disarm(&mut self) {}
    ///     fn pend(&mut self) {}
    ///     fn step_word(&mut self, _: u32) {}
    ///     fn dir_word(&mut self, _: usize, _: u32) {}
    ///     fn settle(&mut self) {}
    /// }
    /// let ring = EventRing::<16, 3>::new();
    /// let mut player = RingPlayer::<3>::new(RingTiming::for_tick(8));
    /// player.service::<STATS_FULL, 16, ThreePorts>(&ring, &mut ThreePorts, &SharedPlayStats::new());
    /// ```
    #[inline(always)]
    fn step_port_word(&mut self, port: usize, w: u32) {
        const {
            assert!(
                Self::STEP_PORTS == 1,
                "a StepIo of several STEP ports implements step_port_word"
            )
        };
        let _ = port;
        self.step_word(w);
    }
    /// The GPIO writes so far have reached the pins before the next
    /// counter read (H7: an ODR read and a DSB, the posted stores
    /// drained). Default: nothing (G0: the store reaches the pin before
    /// the next instruction's counter read); an I/O with
    /// [`StepIo::STEP_PORTS`] above 1 must say how its writes settle (the
    /// default does not compile there).
    #[inline(always)]
    fn settle(&mut self) {
        const {
            assert!(
                Self::STEP_PORTS == 1,
                "a StepIo of several STEP ports implements settle"
            )
        };
    }
}

/// Pulse, DIR and spacing rules and the handler's run bounds, in device
/// ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayTiming {
    /// STEP active, timed from a counter read after the set store.
    pub high: u32,
    /// STEP inactive after a falling edge before the next set write.
    pub low: u32,
    /// DIR written at least this long before the motor's next STEP edge.
    pub dir_setup: u32,
    /// DIR written at least this long after the motor's last STEP edge.
    pub dir_hold: u32,
    /// Least time between two steps of one motor (also the graceful burst
    /// above the precise rate).
    pub min_period: u32,
    /// The handler arms the compare this long before the action it is
    /// for, and spins to the action's exact device tick before the write:
    /// it covers the exception entry and the code before the spin, so a
    /// step reached by a compare entry and one reached inside a run are
    /// written at the same offset from their time (calibration constant).
    pub lead: u32,
    /// The same for a compare armed by the filler for an idle motor
    /// ([`Queues::arm_idle`]): the entry first takes the motor's queue
    /// entry, so it needs more.
    pub lead_kick: u32,
    /// The next action at most this far away is waited for in the same
    /// run (spin) instead of armed: an exit and re-entry cost about as
    /// much. At least `lead`.
    pub near: u32,
    /// Motors due within this of the earliest one share its write (they
    /// step at most this early; every spacing and DIR clamp adds it, so
    /// the rules hold for an early step too).
    pub group: u32,
    /// Most STEP writes per run; then the handler returns with the next
    /// instant armed no earlier than `resume` later.
    pub max_pulses: u32,
    /// Least device ticks from a capped return to the next entry.
    pub resume: u32,
    /// Device ticks of each entry the handler cannot time itself
    /// (exception entry and exit, prologue, the last store): added to
    /// [`PlayStats::busy`].
    pub overhead: u32,
    /// Device ticks per microsecond.
    pub ticks_per_us: u32,
}

impl PlayTiming {
    /// The G0 at an 8 MHz device tick: high and low as `step::emit` (3
    /// ticks, at least 250 ns), DIR setup and hold 1 us, least period 2 us,
    /// compare lead 1 us (2 us for an idle motor), spin below 2 us,
    /// group 0.5 us, runs of 4 writes, resume after 3 us.
    pub const fn for_tick(tick_hz: u32) -> Self {
        let t = crate::step::StepTiming::for_tick(tick_hz);
        let us = tick_hz / 1_000_000;
        let us = if us == 0 { 1 } else { us };
        Self {
            high: t.high_ticks,
            low: t.low_ticks,
            dir_setup: us,
            dir_hold: us,
            min_period: us.saturating_mul(2),
            lead: us,
            lead_kick: us.saturating_mul(2),
            near: us.saturating_mul(2),
            group: us / 2,
            max_pulses: 4,
            resume: us.saturating_mul(3),
            // Exception entry and exit (15 + 13 cycles on the M0+) plus
            // the pushes and pops: about 5 ticks at 8 cycles per tick.
            overhead: 5,
            ticks_per_us: us,
        }
    }

    /// The rules hold together: pulses fit the least period, the resume
    /// gap is above the spin threshold, the leads are ordered.
    pub const fn valid(&self) -> bool {
        self.high >= 1
            && self.low >= 1
            && self.min_period >= self.high.saturating_add(self.low)
            && self.resume > self.near
            && self.near >= self.lead
            && self.lead_kick >= self.lead
            && self.max_pulses >= 1
            && self.group < self.min_period
    }
}

/// Upper edges of the step-lateness histogram bins in nanoseconds (pin
/// write minus the step's own planned time); the last bin is everything
/// above the last edge. A step written early (a shared write within
/// [`PlayTiming::group`]) counts in the first bin.
pub const LATE_EDGES_NS: [u32; 6] = [250, 500, 1_000, 2_000, 4_000, 8_000];
/// Bins of the lateness histogram.
pub const LATE_BINS: usize = LATE_EDGES_NS.len() + 1;
/// Steps in bins from this one on count as late ([`PlayStats::late_steps`]:
/// more than 1 us after their planned time).
pub const LATE_FROM_BIN: usize = 3;

/// Statistics levels of [`Player::service`]: the busy total only (every
/// build: the overrun accounting needs it).
pub const STATS_BUSY: u8 = 0;
/// Busy, entries and steps (the bench's lean variant: the true cost).
pub const STATS_LEAN: u8 = 1;
/// Everything in [`PlayStats`] (the bench).
pub const STATS_FULL: u8 = 2;

/// The handler's statistics (counters since boot, wrapping; maxima since
/// the last reset request). Which ones are kept depends on the level
/// ([`STATS_BUSY`], [`STATS_LEAN`], [`STATS_FULL`]); the others stay 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlayStats {
    /// Handler entries (runs). Lean.
    pub entries: u32,
    /// STEP set writes (coincident steps of several motors are one).
    pub pulses: u32,
    /// Motor steps emitted. Lean.
    pub steps: u32,
    /// Steps written more than 1 us after their planned time
    /// ([`LATE_FROM_BIN`]; late, not lost).
    pub late_steps: u32,
    /// DIR writes.
    pub dirs: u32,
    /// Runs that returned at the write cap ([`PlayTiming::max_pulses`]).
    pub capped: u32,
    /// Device ticks spent in the handler: each run's own time (entry to
    /// the statistics stored, the busy store excepted) plus
    /// [`PlayTiming::overhead`]. Every level.
    pub busy: u32,
    /// Longest run (device ticks, [`PlayTiming::overhead`] included like
    /// each run's share of `busy`; published with the next run).
    pub run_max: u32,
    /// Largest step lateness (pin write minus planned time, device ticks).
    pub late_max: u32,
    /// Steps by lateness ([`LATE_EDGES_NS`]).
    pub late_hist: [u32; LATE_BINS],
    /// Steps dropped by [`Player::drop_all`] (lock-outs).
    pub dropped: u32,
}

/// [`PlayStats`] for other contexts: written (plain stores) by the
/// handler only, read anywhere; the maxima restart when a reader asks.
#[derive(Debug, Default)]
pub struct SharedPlayStats {
    words: [AtomicU32; SHARED_WORDS],
    reset_req: AtomicU32,
}

const SHARED_WORDS: usize = 11 + LATE_BINS;
const W_ENTRIES: usize = 0;
const W_STEPS: usize = 2;
const BUSY: usize = 6;
const HIST0: usize = 11;

impl SharedPlayStats {
    /// Zeroed (const: a `static`).
    pub const fn new() -> Self {
        Self {
            words: [const { AtomicU32::new(0) }; SHARED_WORDS],
            reset_req: AtomicU32::new(0),
        }
    }

    /// Ask the handler to restart its maxima (one reader).
    pub fn request_reset(&self) {
        let r = self.reset_req.load(Ordering::Relaxed);
        self.reset_req.store(r.wrapping_add(1), Ordering::Relaxed);
    }

    /// The last published statistics. Taken in a context the handler
    /// preempts, the words can come from two runs; [`SharedPlayStats::read`]
    /// re-reads until they do not.
    pub fn snapshot(&self) -> PlayStats {
        let g = |i: usize| self.words.get(i).map_or(0, |w| w.load(Ordering::Relaxed));
        let mut late_hist = [0u32; LATE_BINS];
        for (i, h) in late_hist.iter_mut().enumerate() {
            *h = g(HIST0.wrapping_add(i));
        }
        PlayStats {
            entries: g(W_ENTRIES),
            pulses: g(1),
            steps: g(W_STEPS),
            late_steps: g(3),
            dirs: g(4),
            capped: g(5),
            busy: g(BUSY),
            run_max: g(7),
            late_max: g(8),
            dropped: g(9),
            late_hist,
        }
    }

    /// A consistent snapshot: the busy total (stored last in every run)
    /// is read before and after; re-read (at most four times) when a run
    /// published in between.
    pub fn read(&self) -> PlayStats {
        let mut s = self.snapshot();
        for _ in 0..4 {
            let s2 = self.snapshot();
            if s2.busy == s.busy {
                break;
            }
            s = s2;
        }
        s
    }

    /// [`PlayStats::busy`] alone (one load).
    #[inline(always)]
    pub fn busy(&self) -> u32 {
        self.words
            .get(BUSY)
            .map_or(0, |w| w.load(Ordering::Relaxed))
    }

    /// A device tick (`now`, read in a context the handler preempts) and
    /// the busy total that belong together: no handler run ended between
    /// the two reads (re-read when one did). Bounded: four tries.
    #[inline(always)]
    pub fn busy_at(&self, now: impl Fn() -> u32) -> (u32, u32) {
        let mut b = self.busy();
        let mut t = now();
        for _ in 0..4 {
            let b2 = self.busy();
            if b2 == b {
                break;
            }
            b = b2;
            t = now();
        }
        (t, b)
    }

    #[inline(always)]
    fn store(&self, i: usize, v: u32) {
        if let Some(w) = self.words.get(i) {
            w.store(v, Ordering::Relaxed);
        }
    }

    /// The reader's reset request count (a handler restarts its maxima
    /// when it changed).
    #[inline(always)]
    pub(crate) fn reset_req(&self) -> u32 {
        self.reset_req.load(Ordering::Relaxed)
    }

    /// The lean level's counters (entries and steps).
    #[inline(always)]
    pub(crate) fn publish_lean(&self, s: &PlayStats) {
        self.store(W_ENTRIES, s.entries);
        self.store(W_STEPS, s.steps);
    }

    /// The busy total (stored last in every run).
    #[inline(always)]
    pub(crate) fn publish_busy(&self, busy: u32) {
        self.store(BUSY, busy);
    }

    /// Everything but the busy total (stored last by the caller).
    #[inline(never)]
    pub(crate) fn publish(&self, s: &PlayStats) {
        let v = [
            s.entries,
            s.pulses,
            s.steps,
            s.late_steps,
            s.dirs,
            s.capped,
            s.busy,
            s.run_max,
            s.late_max,
            s.dropped,
            0,
        ];
        for (i, (w, x)) in self
            .words
            .iter()
            .zip(v.iter().chain(s.late_hist.iter()))
            .enumerate()
        {
            if i != BUSY {
                w.store(*x, Ordering::Relaxed);
            }
        }
    }
}

/// What the handler left behind when it returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The compare is armed (or the interrupt pended) for this instant.
    Armed(u32),
    /// No motor has anything to play: nothing armed (the filler arms the
    /// compare when it queues for an idle motor).
    Idle,
}

const MM: usize = MAX_MOTORS;
const IM: usize = MM - 1;
const _: () = assert!(MM.is_power_of_two());
/// [`Mot::flags`]: `last` is valid.
const F_LAST: u8 = 1;
/// [`Mot::flags`]: the next action is the DIR write.
const F_DIR: u8 = 2;
/// [`Mot::dir`], [`Mot::want`]: forward, backward (0: unknown).
const DIR_FWD: u8 = 1;
const DIR_REV: u8 = 2;

/// One motor's playing state, 32 bytes (the index is a shift), every
/// field the step path needs behind one pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
struct Mot {
    /// Device tick of the next action (a step, or the DIR write with
    /// `F_DIR`): the spacing and DIR clamps applied.
    due: u32,
    /// Planned time of the next step (integer and Q.16 fraction).
    step_at: u32,
    frac: u32,
    interval: u32,
    /// Steps left in the current entry.
    left: u32,
    /// Counter at this motor's last STEP set write.
    last: u32,
    /// STEP set word ([`MotorBits::step`]).
    step: u32,
    flags: u8,
    /// DIR level on the pin: 0 unknown (first entry writes it),
    /// [`DIR_FWD`], [`DIR_REV`].
    dir: u8,
    want: u8,
    _pad: u8,
}

const _: () = assert!(core::mem::size_of::<Mot>() == 32);

const MOT0: Mot = Mot {
    due: 0,
    step_at: 0,
    frac: 0,
    interval: 0,
    left: 0,
    last: 0,
    step: 0,
    flags: 0,
    dir: 0,
    want: 0,
    _pad: 0,
};

/// The event interrupt's state (owned by it).
///
/// Shaped for the Cortex-M0+ (ksk-3380): the words the step path reads
/// come first, so each is one load at an immediate offset (Thumb-1 reaches
/// 124 bytes); per-motor arrays have [`MAX_MOTORS`] (a power of two)
/// slots indexed with `i & (MAX_MOTORS - 1)`, so the hot path has no
/// bounds checks; only the first `M` are used.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct Player<const M: usize> {
    /// Bit `i`: motor `i` has an action scheduled.
    active: u32,
    last_low: u32,
    kick_seen: u32,
    /// Copies of [`PlayTiming`] fields the step path reads.
    near: u32,
    lead: u32,
    low: u32,
    high: u32,
    /// `min_period + group`: the spacing clamp of a motor's next step.
    space: u32,
    /// `dir_setup + group`, `dir_hold + group`: the DIR clamps.
    dir_space: u32,
    hold_space: u32,
    max_pulses: u32,
    overhead: u32,
    /// Statistics (the level's fields, [`Player::service`]).
    pub stats: PlayStats,
    m: [Mot; MM],
    bits: [MotorBits; MM],
    t: PlayTiming,
    reset_seen: u32,
    late_edges: [u32; LATE_EDGES_NS.len()],
    /// The checkpoint count seen at the last refill
    /// ([`Queues::epoch_any`]), and per motor the quiet epoch seen then
    /// ([`Queues::epoch`]): a change means the filler saw the motor quiet
    /// for [`QUIET`] ticks or more, so [`Mot::last`] is history (K-808).
    /// Outside [`Mot`], which the step path reads and which stays 32
    /// bytes; only [`Player::refill`] reads them.
    seen_any: u32,
    seen_epoch: [u32; MM],
}

impl<const M: usize> Player<M> {
    /// Every motor idle, DIR unknown.
    pub const fn new(bits: [MotorBits; M], t: PlayTiming) -> Self {
        const { assert!(M <= MAX_MOTORS) };
        let mut late_edges = [0u32; LATE_EDGES_NS.len()];
        let mut b = [MotorBits {
            step: 0,
            dir_port: 0,
            dir_fwd: 0,
            dir_rev: 0,
        }; MM];
        let mut m = [MOT0; MM];
        let mut i = 0;
        #[allow(clippy::indexing_slicing)]
        while i < late_edges.len() {
            late_edges[i] = LATE_EDGES_NS[i].saturating_mul(t.ticks_per_us) / 1000;
            i = i.wrapping_add(1);
        }
        let mut i = 0;
        #[allow(clippy::indexing_slicing)]
        while i < M {
            b[i] = bits[i];
            m[i].step = bits[i].step;
            i = i.wrapping_add(1);
        }
        Self {
            active: 0,
            last_low: 0,
            kick_seen: 0,
            near: t.near,
            lead: t.lead,
            low: t.low,
            high: t.high,
            space: t.min_period.wrapping_add(t.group),
            dir_space: t.dir_setup.wrapping_add(t.group),
            hold_space: t.dir_hold.wrapping_add(t.group),
            max_pulses: t.max_pulses,
            overhead: t.overhead,
            stats: PlayStats {
                entries: 0,
                pulses: 0,
                steps: 0,
                late_steps: 0,
                dirs: 0,
                capped: 0,
                busy: 0,
                run_max: 0,
                late_max: 0,
                late_hist: [0; LATE_BINS],
                dropped: 0,
            },
            m,
            bits: b,
            t,
            reset_seen: 0,
            late_edges,
            seen_any: 0,
            seen_epoch: [0; MM],
        }
    }

    /// Motors with an action scheduled (bit per motor).
    pub const fn active(&self) -> u32 {
        self.active
    }

    /// Steps not yet emitted that the handler holds (taken entries).
    pub fn holding(&self) -> u32 {
        self.m.iter().take(M).fold(0, |a, m| a.wrapping_add(m.left))
    }

    /// Lock-out (the caller has the interrupt masked; it runs no further
    /// entry before this returns): drop every step not yet emitted, the
    /// taken entries and the queued ones. DIR stays as it is on the pins.
    /// Returns the steps dropped.
    pub fn drop_all<const QM: usize>(&mut self, q: &Queues<QM>) -> u32 {
        let mut n = 0u32;
        for (i, m) in self.m.iter_mut().enumerate().take(M) {
            n = n.wrapping_add(m.left);
            m.left = 0;
            m.flags &= !F_DIR;
            while let Some(e) = q.pop(i) {
                n = n.wrapping_add(u32::from(e.steps.unsigned_abs()));
            }
        }
        self.active = 0;
        q.set_idle(all_bits(M));
        q.armed_on.store(0, Ordering::Relaxed);
        self.stats.dropped = self.stats.dropped.wrapping_add(n);
        n
    }

    /// The handler body: play what is due, return with the compare armed
    /// for the earliest motor or idle. `S`: the statistics level
    /// ([`STATS_BUSY`], [`STATS_LEAN`], [`STATS_FULL`]); the busy total is
    /// kept at every level (the motion tick's overrun accounting takes the
    /// preemptions out of its cost) and stored last.
    #[inline(always)]
    pub fn service<const S: u8, const QM: usize, IO: StepIo>(
        &mut self,
        q: &Queues<QM>,
        io: &mut IO,
        shared: &SharedPlayStats,
    ) -> Outcome {
        let entry = io.now();
        let kick = q.kick.load(Ordering::Acquire);
        if kick != self.kick_seen {
            self.kick_seen = kick;
            self.refill::<S, QM>(q);
        }
        let out = self.run::<S, QM, IO>(q, io, entry);
        q.set_idle(all_bits(M) & !self.active);
        match out {
            Outcome::Armed(at) => {
                q.armed_at.store(at, Ordering::Relaxed);
                q.armed_on.store(1, Ordering::Relaxed);
            }
            Outcome::Idle => q.armed_on.store(0, Ordering::Relaxed),
        }
        if S >= STATS_LEAN {
            self.stats.entries = self.stats.entries.wrapping_add(1);
            if S >= STATS_FULL {
                self.publish_full(shared);
            } else {
                shared.store(W_ENTRIES, self.stats.entries);
                shared.store(W_STEPS, self.stats.steps);
            }
        }
        // One measurement for the busy total and the maximum.
        // With the entry overhead, as each run's share of `busy`: the mean
        // per entry never exceeds the maximum.
        let run = io.now().wrapping_sub(entry).wrapping_add(self.overhead);
        self.stats.busy = self.stats.busy.wrapping_add(run);
        if S >= STATS_FULL && run > self.stats.run_max {
            self.stats.run_max = run;
        }
        shared.store(BUSY, self.stats.busy);
        out
    }

    #[inline(never)]
    fn publish_full(&mut self, shared: &SharedPlayStats) {
        let req = shared.reset_req.load(Ordering::Relaxed);
        if req != self.reset_seen {
            self.reset_seen = req;
            self.stats.run_max = 0;
            self.stats.late_max = 0;
        }
        shared.publish(&self.stats);
    }

    /// One run: events until the next one is not near, at most
    /// [`PlayTiming::max_pulses`] writes. `now`: a counter read taken just
    /// before (the entry's; after each event the read that timed its last
    /// edge). One motor active (the common sparse case) runs
    /// [`Player::run_one`] in line; several run [`Player::run_many`] out
    /// of line until one is left.
    #[inline(always)]
    // Indices are `i & (MAX_MOTORS - 1)` into `[_; MAX_MOTORS]`: in bounds.
    #[allow(clippy::indexing_slicing)]
    fn run<const S: u8, const QM: usize, IO: StepIo>(
        &mut self,
        q: &Queues<QM>,
        io: &mut IO,
        now: u32,
    ) -> Outcome {
        let a = self.active;
        if a == 0 {
            io.disarm();
            return Outcome::Idle;
        }
        if a & a.wrapping_sub(1) == 0 {
            return self.run_one::<S, QM, IO>(q, io, low_bit(a), now);
        }
        match self.run_many::<S, QM, IO>(q, io, now) {
            Ok(out) => out,
            Err((now, pulses)) => {
                let i = low_bit(self.active);
                let due = self.m[i & IM].due;
                if (due.wrapping_sub(now) as i32) > self.near as i32 && self.arm_for(io, due) {
                    return Outcome::Armed(due.wrapping_sub(self.lead));
                }
                self.run_one_more::<S, QM, IO>(q, io, i, now, due, pulses)
            }
        }
    }

    /// The run while several motors are active: per event one pass finds
    /// the earliest action and, when it is near, a second collects the
    /// motors due within `group` of it ([`Player::event_many`]). `Err`
    /// (counter read, writes so far) when one motor is left, for
    /// [`Player::run_one`].
    #[inline(never)]
    fn run_many<const S: u8, const QM: usize, IO: StepIo>(
        &mut self,
        q: &Queues<QM>,
        io: &mut IO,
        mut now: u32,
    ) -> Result<Outcome, (u32, u32)> {
        let mut pulses = 0u32;
        loop {
            let a = self.active;
            if a == 0 {
                io.disarm();
                return Ok(Outcome::Idle);
            }
            if a & a.wrapping_sub(1) == 0 {
                return Err((now, pulses));
            }
            let best = self.earliest(a, now);
            let due = now.wrapping_add(best as u32);
            if best > self.near as i32 && self.arm_for(io, due) {
                return Ok(Outcome::Armed(due.wrapping_sub(self.lead)));
            }
            if pulses >= self.max_pulses {
                return Ok(self.yield_at::<S, IO>(io, due));
            }
            pulses = pulses.wrapping_add(1);
            now = self.event_many::<S, QM, IO>(q, io, a, now, best);
        }
    }

    /// Arm the compare `lead` before `due`; `true` when it is still ahead
    /// after the write (the match will come), else disarmed again.
    #[inline(always)]
    fn arm_for<IO: StepIo>(&self, io: &mut IO, due: u32) -> bool {
        let at = due.wrapping_sub(self.lead);
        io.arm(at);
        if (at.wrapping_sub(io.now()) as i32) > 0 {
            return true;
        }
        io.disarm();
        false
    }

    /// The run with one motor, `i`, active (the hot path): the common
    /// run of one event and the next one armed is straight-line code (the
    /// motor's state behind one pointer, no scan, the entry's next step or
    /// next entry taken in place); a run that goes on (the next action
    /// near) continues in [`Player::run_one_more`]. Same actions in the
    /// same order as the general loop.
    #[inline(always)]
    // Indices are `i & (MAX_MOTORS - 1)` into `[_; MAX_MOTORS]`: in bounds.
    #[allow(clippy::indexing_slicing)]
    fn run_one<const S: u8, const QM: usize, IO: StepIo>(
        &mut self,
        q: &Queues<QM>,
        io: &mut IO,
        i: usize,
        now: u32,
    ) -> Outcome {
        let due = self.m[i & IM].due;
        if (due.wrapping_sub(now) as i32) > self.near as i32 && self.arm_for(io, due) {
            return Outcome::Armed(due.wrapping_sub(self.lead));
        }
        // The first write of a run (`max_pulses >= 1`, `PlayTiming::valid`).
        let Some(now) = self.event_one::<S, QM, IO>(q, io, i, now, due) else {
            return Outcome::Idle;
        };
        let due = self.m[i & IM].due;
        if (due.wrapping_sub(now) as i32) > self.near as i32 && self.arm_for(io, due) {
            return Outcome::Armed(due.wrapping_sub(self.lead));
        }
        // The compare passed while arming, or the next action is near.
        self.run_one_more::<S, QM, IO>(q, io, i, now, due, 1)
    }

    /// [`Player::run_one`] after its first event when the next action is
    /// near (or its compare passed while arming), and the rest of a run
    /// that started with several motors active: the loop from the next
    /// event on (`pulses` writes made so far, `due` the motor's next
    /// action, near or passed, `now` a counter read).
    #[inline(never)]
    // Indices are `i & (MAX_MOTORS - 1)` into `[_; MAX_MOTORS]`: in bounds.
    #[allow(clippy::indexing_slicing)]
    fn run_one_more<const S: u8, const QM: usize, IO: StepIo>(
        &mut self,
        q: &Queues<QM>,
        io: &mut IO,
        i: usize,
        mut now: u32,
        mut due: u32,
        mut pulses: u32,
    ) -> Outcome {
        loop {
            if pulses >= self.max_pulses {
                return self.yield_at::<S, IO>(io, due);
            }
            pulses = pulses.wrapping_add(1);
            let Some(n) = self.event_one::<S, QM, IO>(q, io, i, now, due) else {
                return Outcome::Idle;
            };
            now = n;
            due = self.m[i & IM].due;
            if (due.wrapping_sub(now) as i32) > self.near as i32 && self.arm_for(io, due) {
                return Outcome::Armed(due.wrapping_sub(self.lead));
            }
        }
    }

    /// The action of the one active motor `i`, due at `due` (`now`: an
    /// earlier counter read): its DIR write, or its step. `Some(counter
    /// read after it)`, or `None` when the motor has nothing more (then
    /// idle, the compare disarmed).
    #[inline(always)]
    // Indices are `i & (MAX_MOTORS - 1)` into `[_; MAX_MOTORS]`: in bounds.
    #[allow(clippy::indexing_slicing)]
    fn event_one<const S: u8, const QM: usize, IO: StepIo>(
        &mut self,
        q: &Queues<QM>,
        io: &mut IO,
        i: usize,
        now: u32,
        due: u32,
    ) -> Option<u32> {
        self.spin_to(io, now, due);
        if self.m[i & IM].flags & F_DIR != 0 {
            return Some(self.dir_actions::<S, IO>(io, 1 << i));
        }
        let set = self.m[i & IM].step;
        let planned = self.m[i & IM].step_at;
        io.step_word(set);
        let s = io.now();
        let more = self.advance::<S, QM>(q, i, s);
        let n = self.pulse_end::<S, IO>(io, s, set);
        if S >= STATS_FULL {
            // After the falling edge: the bench image's pin timing is the
            // normal image's.
            self.note_late_at(s, planned);
        }
        if !more {
            self.active &= !(1 << i);
            io.disarm();
            return None;
        }
        Some(n)
    }

    /// The action of several active motors `a`, the earliest `best` after
    /// `now`: every motor due within `group` of it shares it. Returns a
    /// counter read taken after it.
    #[inline(never)]
    fn event_many<const S: u8, const QM: usize, IO: StepIo>(
        &mut self,
        q: &Queues<QM>,
        io: &mut IO,
        a: u32,
        now: u32,
        best: i32,
    ) -> u32 {
        let (set, pulsed, dirs) = self.collect(a, now, best.wrapping_add(self.t.group as i32));
        self.spin_to(io, now, now.wrapping_add(best as u32));
        let mut w = now;
        if dirs != 0 {
            w = self.dir_actions::<S, IO>(io, dirs);
        }
        // `collect` always includes the earliest motor, so `set` is nonzero
        // here; `w` (a stale read when no DIR was written) is returned
        // only for that unreachable case.
        debug_assert!(set != 0 || dirs != 0);
        if set == 0 {
            return w;
        }
        let mut planned = [0u32; M];
        if S >= STATS_FULL {
            for (i, p) in planned.iter_mut().enumerate() {
                *p = self.m.get(i).map_or(0, |m| m.step_at);
            }
        }
        io.step_word(set);
        let s = io.now();
        for i in 0..M {
            if pulsed & (1 << i) != 0 && !self.advance::<S, QM>(q, i, s) {
                self.active &= !(1 << i);
            }
        }
        let n = self.pulse_end::<S, IO>(io, s, set);
        if S >= STATS_FULL {
            for (i, p) in planned.iter().enumerate() {
                if pulsed & (1 << i) != 0 {
                    self.note_late_at(s, *p);
                }
            }
        }
        n
    }

    /// Bench statistics of one step written at `s`, planned at `planned`.
    #[inline(never)]
    fn note_late_at(&mut self, s: u32, planned: u32) {
        note_late(
            &mut self.stats,
            &self.late_edges,
            s.wrapping_sub(planned) as i32,
        );
    }

    /// Low time since the last falling edge (an unsigned age: a falling
    /// edge 2^31 ticks or more ago is old, not ahead; `now` an earlier
    /// read: if the low time had passed then it has now), then the
    /// action's own device tick.
    #[inline(always)]
    fn spin_to<IO: StepIo>(&self, io: &mut IO, now: u32, due: u32) {
        if now.wrapping_sub(self.last_low) < self.low {
            io.wait_until(self.last_low.wrapping_add(self.low));
        }
        io.wait_until(due);
    }

    /// The pulsed motors have advanced (during the high time): the rest of
    /// the high time, the falling edge. Returns the counter read after it.
    #[inline(always)]
    fn pulse_end<const S: u8, IO: StepIo>(&mut self, io: &mut IO, s: u32, set: u32) -> u32 {
        if S >= STATS_FULL {
            self.stats.pulses = self.stats.pulses.wrapping_add(1);
        }
        io.wait_until(s.wrapping_add(self.high));
        io.step_word(set.rotate_left(16));
        let n = io.now();
        self.last_low = n;
        n
    }

    /// The earliest action of the motors in `a`, relative to `now`.
    // Indices are `i & (MAX_MOTORS - 1)` into `[_; MAX_MOTORS]`: in bounds.
    #[allow(clippy::indexing_slicing)]
    #[inline(always)]
    fn earliest(&self, a: u32, now: u32) -> i32 {
        let mut best = i32::MAX;
        for i in 0..M {
            if a & (1 << i) != 0 {
                let d = self.m[i & IM].due.wrapping_sub(now) as i32;
                if d < best {
                    best = d;
                }
            }
        }
        best
    }

    /// The motors in `a` due at most `lim` after `now`: (STEP word,
    /// motors to pulse, motors whose DIR write is due).
    // Indices are `i & (MAX_MOTORS - 1)` into `[_; MAX_MOTORS]`: in bounds.
    #[allow(clippy::indexing_slicing)]
    #[inline(always)]
    fn collect(&self, a: u32, now: u32, lim: i32) -> (u32, u32, u32) {
        let (mut set, mut pulsed, mut dirs) = (0u32, 0u32, 0u32);
        for i in 0..M {
            if a & (1 << i) != 0 {
                let m = &self.m[i & IM];
                if (m.due.wrapping_sub(now) as i32) <= lim {
                    if m.flags & F_DIR != 0 {
                        dirs |= 1 << i;
                    } else {
                        set |= m.step;
                        pulsed |= 1 << i;
                    }
                }
            }
        }
        (set, pulsed, dirs)
    }

    /// DIR writes of the motors in `dirs` (their own action: the hold
    /// after the last edge is in `due`); the first step after it waits
    /// for the setup. Returns the counter read after the last write.
    #[cold]
    #[inline(never)]
    // Indices are `i & (MAX_MOTORS - 1)` into `[_; MAX_MOTORS]`: in bounds.
    #[allow(clippy::indexing_slicing)]
    fn dir_actions<const S: u8, IO: StepIo>(&mut self, io: &mut IO, dirs: u32) -> u32 {
        let t = self.t;
        let mut w = 0;
        for i in 0..M {
            if dirs & (1 << i) == 0 {
                continue;
            }
            let b = self.bits[i & IM];
            let m = &mut self.m[i & IM];
            io.dir_word(
                usize::from(b.dir_port),
                if m.want == DIR_FWD {
                    b.dir_fwd
                } else {
                    b.dir_rev
                },
            );
            w = io.now();
            m.dir = m.want;
            m.flags &= !F_DIR;
            let mut due = later(m.step_at, w.wrapping_add(t.dir_setup).wrapping_add(t.group));
            if m.flags & F_LAST != 0 {
                due = later(due, m.last.wrapping_add(t.min_period).wrapping_add(t.group));
            }
            m.due = due;
            if S >= STATS_FULL {
                self.stats.dirs = self.stats.dirs.wrapping_add(1);
            }
        }
        w
    }

    /// Take entries for motors without an action (after a kick).
    ///
    /// The quiet epoch is checked here, the one path by which a motor
    /// starts again after having nothing to play (K-808): a motor whose
    /// entry [`Player::advance`] takes was playing the entry before it,
    /// whose steps are at most a motion tick away, so its [`Mot::last`]
    /// cannot have gone stale there. A motor the filler saw queue nothing
    /// for [`QUIET`] device ticks or more forgets its last step, however
    /// the freshness window in [`Player::take`] compares (a counter that
    /// wrapped past it looks fresh).
    #[inline(never)]
    fn refill<const S: u8, const QM: usize>(&mut self, q: &Queues<QM>) {
        // One word for every motor: the per-motor epochs are read only
        // when the filler has made a checkpoint since the last refill
        // (once per `QUIET` ticks at most, so cold).
        let any = q.epoch_any();
        if any != self.seen_any {
            self.seen_any = any;
            self.forget_quiet(q);
        }
        for i in 0..M {
            if self.active & (1 << i) == 0 && self.take(q, i) {
                self.active |= 1 << i;
            }
        }
    }

    /// Forget the last step of every motor the filler saw quiet
    /// ([`Player::refill`], K-808). Also for a motor that still has an
    /// action: nothing was queued for it for [`QUIET`] ticks, so every
    /// step it holds is that old too and no spacing clamp of its next
    /// entry can bind.
    #[cold]
    #[inline(never)]
    // Indices are `i & (MAX_MOTORS - 1)` into `[_; MAX_MOTORS]`: in bounds.
    #[allow(clippy::indexing_slicing)]
    fn forget_quiet<const QM: usize>(&mut self, q: &Queues<QM>) {
        for i in 0..M {
            let e = q.epoch(i);
            if self.seen_epoch[i & IM] != e {
                self.seen_epoch[i & IM] = e;
                self.m[i & IM].flags &= !F_LAST;
            }
        }
    }

    /// Return with the next entry armed `resume` from now (or at `due`
    /// when later): the cap of one run.
    #[cold]
    #[inline(never)]
    fn yield_at<const S: u8, IO: StepIo>(&mut self, io: &mut IO, due: u32) -> Outcome {
        if S >= STATS_FULL {
            self.stats.capped = self.stats.capped.wrapping_add(1);
        }
        let mut at = io.now().wrapping_add(self.t.resume);
        if (due.wrapping_sub(at) as i32) > 0 {
            at = due;
        }
        io.arm(at);
        if (at.wrapping_sub(io.now()) as i32) <= 0 {
            io.pend();
        }
        Outcome::Armed(at)
    }

    /// Motor `i` stepped at `s`: the next step of its entry, or its next
    /// entry; `false` when it has nothing more (the caller clears its
    /// active bit).
    #[inline(always)]
    // Indices are `i & (MAX_MOTORS - 1)` into `[_; MAX_MOTORS]`: in bounds.
    #[allow(clippy::indexing_slicing)]
    fn advance<const S: u8, const QM: usize>(&mut self, q: &Queues<QM>, i: usize, s: u32) -> bool {
        if S >= STATS_LEAN {
            self.stats.steps = self.stats.steps.wrapping_add(1);
        }
        let space = self.space;
        let m = &mut self.m[i & IM];
        m.last = s;
        m.flags |= F_LAST;
        m.left = m.left.wrapping_sub(1);
        if m.left != 0 {
            let f = m.frac.wrapping_add(m.interval & 0xFFFF);
            m.step_at = m
                .step_at
                .wrapping_add(m.interval >> 16)
                .wrapping_add(f >> 16);
            m.frac = f & 0xFFFF;
            m.due = later(m.step_at, s.wrapping_add(space));
            return true;
        }
        self.take(q, i)
    }

    /// Motor `i` begins its next queued entry, read straight from the
    /// queue into its state; `false` when there is none (or it has no
    /// steps, which the filler never queues). Out of line: in line, the
    /// compiler hoists its queue addresses out of the run loop, which
    /// costs every entry more than the call.
    #[inline(never)]
    // Indices are `i & (MAX_MOTORS - 1)` into `[_; MAX_MOTORS]`: in bounds.
    #[allow(clippy::indexing_slicing)]
    fn take<const QM: usize>(&mut self, q: &Queues<QM>, i: usize) -> bool {
        let Some((first, interval, w3)) = q.pop_play(i) else {
            return false;
        };
        let (space, dir_space, hold_space) = (self.space, self.dir_space, self.hold_space);
        let m = &mut self.m[i & IM];
        let steps = w3 as u16 as i16;
        m.step_at = first;
        m.frac = w3 >> 16;
        m.interval = interval;
        m.left = u32::from(steps.unsigned_abs());
        if steps == 0 {
            return false;
        }
        // The last step counts for the spacing and DIR rules only when it
        // is recent: within 2^30 ticks (134 s at 8 MHz) of the entry's
        // first step, either side (a late entry starts before it). A gap
        // the window cannot judge (it wrapped past 2^30) is only reachable
        // through an idle motor, whose flag [`Player::refill`] has
        // cleared by then (K-808).
        let last = m.last;
        let mut flags = m.flags;
        if (first.wrapping_sub(last) as i32).unsigned_abs() >= 1 << 30 {
            flags &= !F_LAST;
        }
        let has_last = flags & F_LAST != 0;
        let dir = if steps > 0 { DIR_FWD } else { DIR_REV };
        let mut due;
        if dir != m.dir {
            // DIR its own action: setup before the first step, hold after
            // the last one. Less the group window: the step after it waits
            // for `w + setup + group` (`dir_actions`), so on time.
            m.want = dir;
            flags |= F_DIR;
            due = first.wrapping_sub(dir_space);
            if has_last {
                due = later(due, last.wrapping_add(hold_space));
            }
        } else {
            due = first;
            if has_last {
                due = later(due, last.wrapping_add(space));
            }
        }
        m.flags = flags;
        m.due = due;
        true
    }
}

/// One step's lateness `late` (device ticks, negative: early) into the
/// histogram, the maximum and the late count (bench).
#[inline(never)]
pub(crate) fn note_late(s: &mut PlayStats, edges: &[u32; LATE_EDGES_NS.len()], late: i32) {
    let l = if late < 0 { 0 } else { late as u32 };
    s.late_max = s.late_max.max(l);
    let mut bin = edges.len();
    for (i, e) in edges.iter().enumerate() {
        if l <= *e {
            bin = i;
            break;
        }
    }
    if bin >= LATE_FROM_BIN {
        s.late_steps = s.late_steps.wrapping_add(1);
    }
    if let Some(h) = s.late_hist.get_mut(bin) {
        *h = h.wrapping_add(1);
    }
}

/// Index of the lowest set bit of `a` (`a != 0`): the isolated bit
/// times a de Bruijn constant indexes a table (the M0+ has no CLZ; its
/// multiply takes one cycle on the G0).
#[inline(always)]
#[allow(clippy::indexing_slicing)]
const fn low_bit(a: u32) -> usize {
    const T: [u8; 32] = [
        0, 1, 28, 2, 29, 14, 24, 3, 30, 22, 20, 15, 25, 17, 4, 8, 31, 27, 13, 23, 21, 19, 16, 7,
        26, 12, 18, 6, 11, 5, 10, 9,
    ];
    // The index is below 32 by the shift.
    T[((a & a.wrapping_neg()).wrapping_mul(0x077C_B531) >> 27) as usize] as usize
}

/// The later of two device ticks (wrapping, within 2^31 of each other).
#[inline(always)]
pub(crate) const fn later(a: u32, b: u32) -> u32 {
    if (b.wrapping_sub(a) as i32) > 0 { b } else { a }
}

const fn all_bits(m: usize) -> u32 {
    if m >= 32 {
        u32::MAX
    } else {
        (1u32 << m).wrapping_sub(1)
    }
}

// ------------------------------------------------------------ limits

/// The step event interrupt's life on the G0 timed outputs, in boot
/// order: **not started** (reset), **running** (the board's `start()`,
/// once, in `motion::install`, before the motion tick), **stopped** for
/// good (the board's `stop()` after `start()`: `force_safe_levels` from
/// the stall supervisor, the overrun guard's trip or a refused tick;
/// `all_off`; nothing starts it again before reset).
///
/// A stop before `start()` (boot's `safe_outputs_early`, which forces the
/// safe levels before anything runs) leaves it not started, so `start()`
/// still runs it; every other stop before `start()` is terminal (panic,
/// hard fault, bootloader entry) and never reaches `start()`. A `start()`
/// after a stop, or a second one, is refused and changes nothing.
///
/// A stop by the stall supervisor raises `MotionStalled`, which
/// `ClearFault` clears: motion may then resume, and every step handed to
/// the timed output would sit unplayed (the line is masked) while fw-core
/// and the host count it as moved. So the motion tick asks
/// [`EventIrqStop::unplayable`] at its end: unless running, a tick with
/// steps handed over or still waiting drops them and latches the
/// lost-step lock-out (`InternalError`) at once (K-736 review finding 1).
///
/// Load and store only (the Cortex-M0+ has no atomic read-modify-write):
/// `start()` runs once in thread mode before the motion tick, and a stop
/// that preempts it is terminal.
#[derive(Debug, Default)]
pub struct EventIrqStop(AtomicU8);

const IRQ_NOT_STARTED: u8 = 0;
const IRQ_RUNNING: u8 = 1;
const IRQ_STOPPED: u8 = 2;

impl EventIrqStop {
    /// Not started (const: a `static`, all zero).
    pub const fn new() -> Self {
        Self(AtomicU8::new(IRQ_NOT_STARTED))
    }

    /// The board's `start()`: running, when not started yet. `false`
    /// (nothing changed): started before or stopped after a start; the
    /// board then leaves the interrupt off.
    #[inline(always)]
    pub fn start(&self) -> bool {
        if self.0.load(Ordering::Relaxed) != IRQ_NOT_STARTED {
            return false;
        }
        self.0.store(IRQ_RUNNING, Ordering::Relaxed);
        true
    }

    /// The board's `stop()`: stopped for good once started; before
    /// `start()` (the boot's safe levels) nothing changes. A load and a
    /// store: safe in any context, the panic and fault handlers included.
    #[inline(always)]
    pub fn stop(&self) {
        if self.0.load(Ordering::Relaxed) != IRQ_NOT_STARTED {
            self.0.store(IRQ_STOPPED, Ordering::Relaxed);
        }
    }

    /// Stopped for good (after a start).
    pub fn stopped(&self) -> bool {
        self.0.load(Ordering::Relaxed) == IRQ_STOPPED
    }

    /// At the tick's end: `true` when the interrupt is not running
    /// (stopped, or never started) and steps were handed over this tick
    /// (`handed`) or wait to be played (`waiting`, asked only then: the
    /// hot path pays one load): they can never play, so the caller drops
    /// them and latches the lock-out.
    #[inline(always)]
    pub fn unplayable(&self, handed: bool, waiting: impl FnOnce() -> bool) -> bool {
        self.0.load(Ordering::Relaxed) != IRQ_RUNNING && (handed || waiting())
    }
}

/// Cost model of the timed output in device ticks ([`Limits::derive`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IntervalCost {
    /// One handler entry with one STEP pulse: exception entry and exit,
    /// the scan for the earliest motor, the pulse (high and low times
    /// included), the motor's advance, the compare armed, the busy total.
    pub entry: u32,
    /// One more pulse in the same run (a motor due within `near`, or the
    /// graceful burst), its spin not included.
    pub pulse: u32,
    /// The motion tick's fill of one motor sample with steps
    /// ([`Filler::push`] and the hand-over), its evaluation not included.
    pub fill: u32,
    /// The rest of the motion tick with every motor moving (evaluation,
    /// chore, statistics, guard).
    pub other: u32,
}

/// What a timed build advertises, from its cost model.
///
/// Worst case every step is its own handler entry (motors are not in
/// phase; coincident steps would share one). A motor at `L` steps per
/// motion tick then costs `L * entry` handler ticks per motion tick on
/// average. Two bounds: the handler's share, `motors * L * entry <=
/// share`; and the whole motion tick with the handler's preemptions,
/// `other + motors * fill + motors * L * entry <= budget`, so the tick
/// cannot overrun and thread mode keeps the rest. Also `L * min_period <=
/// T` (the graceful burst is the ceiling).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Most whole steps per motor per motion tick (the advertised
    /// `max_steps_per_tick`; 0: not even one fits).
    pub steps_per_tick: u32,
    /// Motors the bound assumes moving at once.
    pub motors: u32,
    /// Device ticks per motion tick the handler may take.
    pub share: u32,
    /// Device ticks per motion tick the whole tick may take.
    pub budget: u32,
    /// The handler's ticks per motion tick at the limit.
    pub handler: u32,
    /// The whole tick at the limit (device ticks).
    pub tick_cost: u32,
}

impl Limits {
    /// The limit for `motors` moving motors, a motion tick of `period`
    /// device ticks of which the handler may take `share_eighths` / 8 and
    /// the whole tick `budget_eighths` / 8, with the least step period
    /// `min_period`.
    pub const fn derive(
        cost: IntervalCost,
        motors: u32,
        period: u32,
        share_eighths: u32,
        budget_eighths: u32,
        min_period: u32,
    ) -> Self {
        let share = (period / 8).saturating_mul(share_eighths);
        let budget = (period / 8).saturating_mul(budget_eighths);
        let cap = match period.checked_div(min_period) {
            Some(c) => c,
            None => 0,
        };
        let mut l = 0u32;
        loop {
            let n = l.saturating_add(1);
            let h = motors.saturating_mul(n).saturating_mul(cost.entry);
            let tick = cost
                .other
                .saturating_add(motors.saturating_mul(cost.fill))
                .saturating_add(h);
            if n > cap || h > share || tick > budget || n > 127 {
                break;
            }
            l = n;
        }
        let handler = motors.saturating_mul(l).saturating_mul(cost.entry);
        Self {
            steps_per_tick: l,
            motors,
            share,
            budget,
            handler,
            tick_cost: cost
                .other
                .saturating_add(motors.saturating_mul(cost.fill))
                .saturating_add(handler),
        }
    }

    /// A sample of `steps` whole steps is within the limit (the board's
    /// per-sample check raises `Late` StopMotion otherwise).
    pub const fn admits(&self, steps: i32) -> bool {
        steps.unsigned_abs() <= self.steps_per_tick
    }
}

/// The G0B1's costs at 64 MHz, 8 cycles per device tick: **data**, the one
/// block to update from a hardware run (the compile-time asserts in
/// `step_events.rs` and the board build recompute the advertised
/// `max_steps_per_tick` from it). PROPOSED; `entry` MEASURED.
///
/// * `entry`, per step event of one motor, exception entry and exit
///   included: 70 device ticks, measured on the SKR (hardware test #173,
///   2026-11-30, lean timed image, one motor, one entry per step: profile
///   a 69.9, profile d 67.9 ticks per step; the QEMU cycle count of the
///   hand-shaped handler, 385 cycles = 48 ticks, undercounted it). Four
///   motors sharing one entry cost 112.8 per entry (28.2 per step), so 70
///   is the conservative, one-step-per-entry figure.
/// * `pulse`: each further motor in the same write, about 40 (not in the
///   limit: coincident steps only make it cheaper).
/// * `fill`: the median fill of one motor's sample measured in #171
///   round C (48 per tick for one motor including the call; 40 per motor
///   for the print mix's kept reciprocals; a reseed is division-free).
/// * `other`: the four-motor print mix's whole tick (typical 290) minus
///   its placement (median 104), round B: per motion tick, so the same at
///   5 kHz (each tick still evaluates every motor once; the housekeeping
///   chore per tick is the same chore).
pub const G0_COST: IntervalCost = IntervalCost {
    entry: 70,
    pulse: 40,
    fill: 40,
    other: 190,
};

/// Device ticks per motion tick of a G0 timed build: 5 kHz at the 8 MHz
/// device tick (user decision 2026-11-30, replacing 10 kHz).
pub const G0_TIMED_PERIOD: u32 = 1600;

/// The G0B1 at 5 kHz ([`G0_TIMED_PERIOD`]): the handler takes at most 1/2
/// of the core, the whole tick at most 7/8 (the overrun guard's window
/// rule, [`crate::tick_guard::budget`]: wall time, handler preemptions
/// included), least step period from [`PlayTiming::for_tick`] at 8 MHz
/// (2 us). PROPOSED.
pub const fn g0_timed(motors: u32) -> Limits {
    Limits::derive(G0_COST, motors, G0_TIMED_PERIOD, 4, 7, 16)
}

// The modelled wall time of a tick at the limit (other work, fills and the
// handler's preemptions) is within the guard's window budget, for every
// motor count a G0 board can have: the advertised limit never trips the
// window rule by the model.
const _: () = {
    let mut m = 1;
    while m <= 8 {
        let l = g0_timed(m);
        assert!(l.budget == crate::tick_guard::budget(G0_TIMED_PERIOD));
        assert!(l.tick_cost <= crate::tick_guard::budget(G0_TIMED_PERIOD));
        m += 1;
    }
};

#[cfg(test)]
#[path = "step_interval_tests.rs"]
mod tests;
