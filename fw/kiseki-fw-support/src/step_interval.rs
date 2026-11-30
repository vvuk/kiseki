// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Precisely timed step output by per-motor step intervals
//! (`docs/step-timing-proposal.md` sections 2, 3(a), 5; `docs/motion.md`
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
//! **Arming race.** The filler and the handler share only the queues and
//! the idle word. The handler runs at a higher priority than the motion
//! tick (G0: TIM2 level 0, SysTick level 1), so each handler run is atomic
//! as seen from the filler. The filler pushes the entry (the tail index
//! store publishes it), then reads the idle word; the handler, in one run,
//! takes entries of idle motors and stores the idle word last. If the run
//! came before the push, the motor's idle bit is set when the filler reads
//! it and the filler pends the interrupt ([`Filler::push`] returns `true`;
//! the board pends once per tick); if after, the run saw the entry. No
//! masking is needed. An entry for a busy motor needs nothing: it is taken
//! when the motor's current entry ends, which is armed already.

use core::sync::atomic::{AtomicU32, Ordering};

/// Fixed-point bits of [`Chord`] and of the reciprocal (Q.24).
pub const CHORD_BITS: u32 = 24;
const ONE: u32 = 1 << CHORD_BITS;
/// Evaluation lead of a timed back end, in motion ticks: samples are
/// evaluated this many motion ticks before their instant. Two: the window
/// of a sample evaluated in a punctual tick starts one to two periods
/// ahead, so a motion tick entered up to one period late (seen: about
/// 50 us of 100 at 10 kHz in bad cases) still queues its entries before
/// their first step is due.
pub const LEAD_TICKS: u32 = 2;
/// Most motors a [`Filler`] / [`Player`] serves (the idle word's bits).
pub const MAX_MOTORS: usize = 8;
/// Entries per motor queue (a power of two). In steady state a motor has
/// the entry being played (taken out of the queue) and up to
/// [`LEAD_TICKS`] queued; four leaves two more for a handler held off for
/// two further motion ticks (200 us at 10 kHz, far beyond any critical
/// section) before [`Filler`] holds one back ([`FillStats::held`]).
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
        // crossing exactly on an integer speed's grid is not placed
        // early.
        self.r = (u32::MAX.checked_div(md).unwrap_or(0)).wrapping_add(1);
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

/// The slow path's first crossing (Q.16 fraction of the tick): one 64/32
/// division, below [`SLOW_D1`] (at most one step per sample there).
#[cold]
#[inline(never)]
fn first_slow(x1: u32, d: u32) -> u32 {
    if d == 0 {
        return 1 << 16;
    }
    (u64::from(x1) << 16)
        .checked_div(u64::from(d))
        .unwrap_or(0)
        .min(1 << 16) as u32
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
pub struct Queues<const M: usize> {
    words: [[[AtomicU32; 4]; QUEUE]; M],
    /// Entries taken (consumer), free running.
    head: [AtomicU32; M],
    /// Entries pushed (producer), free running.
    tail: [AtomicU32; M],
    /// Bit `i`: the handler has nothing to play for motor `i` (written by
    /// the handler only, last in a run).
    idle: AtomicU32,
    /// Bumped by the producer after queueing for an idle motor (before it
    /// pends the interrupt): the handler looks into idle motors' queues
    /// only when this changed, so a compare entry costs no queue reads.
    kick: AtomicU32,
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
            words: [const { [const { [const { AtomicU32::new(0) }; 4] }; QUEUE] }; M],
            head: [const { AtomicU32::new(0) }; M],
            tail: [const { AtomicU32::new(0) }; M],
            idle: AtomicU32::new(all_bits(M)),
            kick: AtomicU32::new(0),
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

    /// Producer: queue `e` for motor `i`; `false` when full (nothing
    /// written).
    #[inline(always)]
    fn push(&self, i: usize, e: &Entry) -> bool {
        let (Some(h), Some(t), Some(w)) = (self.head.get(i), self.tail.get(i), self.words.get(i))
        else {
            return false;
        };
        let tail = t.load(Ordering::Relaxed);
        if tail.wrapping_sub(h.load(Ordering::Acquire)) >= QUEUE as u32 {
            return false;
        }
        if let Some(s) = w.get((tail & QMASK) as usize) {
            let [a, b, c, d] = s;
            a.store(e.first, Ordering::Relaxed);
            b.store(e.interval, Ordering::Relaxed);
            c.store(e.end, Ordering::Relaxed);
            d.store(e.word3(), Ordering::Relaxed);
        }
        t.store(tail.wrapping_add(1), Ordering::Release);
        true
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
    /// An entry held back because the queue was full (pushed first next
    /// time; later entries of the same direction merge into it).
    held: Option<Entry>,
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
    /// Steps that could not be queued (a full queue holding an entry of the
    /// other direction): the count would be wrong, the board latches
    /// `InternalError` ([`crate::step_interval`] callers).
    pub lost: u32,
    /// Most entries queued per motor (high-water, after a push).
    pub queue_max: [u8; MAX_MOTORS],
}

/// The motion tick's side: one [`Entry`] per motor sample with steps.
#[derive(Clone, Copy, Debug)]
pub struct Filler<const M: usize> {
    /// Device ticks per motion tick.
    t: u32,
    tracks: [Track; M],
    held_any: bool,
    /// Statistics.
    pub stats: FillStats,
}

impl<const M: usize> Filler<M> {
    /// For a motion tick of `t` device ticks (`1..=2^14`; `None` outside).
    pub const fn new(t: u32) -> Option<Self> {
        if t == 0 || t > 1 << 14 || M > MAX_MOTORS {
            return None;
        }
        Some(Self {
            t,
            tracks: [Track {
                recip: Recip { r: 0, e: 0 },
                d: 0,
                interval: u32::MAX,
                slow: true,
                held: None,
            }; M],
            held_any: false,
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
    /// idle: the caller pends the event interrupt (once per tick is
    /// enough; module doc "Arming race"). O(1): no per-step work.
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
        self.stats.entries = self.stats.entries.wrapping_add(1);
        self.stats.steps = self.stats.steps.wrapping_add(steps.unsigned_abs());
        if !self.held_any && q.push(motor, &e) {
            self.note_len(q, motor);
            return kick_if_idle(q, motor);
        }
        self.queue_slow(q, motor, e, steps.unsigned_abs())
    }

    #[inline(always)]
    fn note_len<const QM: usize>(&mut self, q: &Queues<QM>, motor: usize) {
        let n = q.len(motor) as u8;
        if let Some(m) = self.stats.queue_max.get_mut(motor)
            && n > *m
        {
            *m = n;
        }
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
        let Some(tr) = self.tracks.get_mut(motor) else {
            return pend;
        };
        match tr.held {
            None => {
                if q.push(motor, &e) {
                    self.note_len(q, motor);
                    return kick_if_idle(q, motor) || pend;
                }
                tr.held = Some(e);
                self.held_any = true;
                self.stats.held = self.stats.held.wrapping_add(1);
            }
            Some(h) if (h.steps > 0) == (e.steps > 0) => {
                let sum = i32::from(h.steps).wrapping_add(i32::from(e.steps));
                if sum.unsigned_abs() <= i16::MAX as u32 {
                    // The handler is far behind: the merged steps come
                    // as a burst at the least period (interval 0).
                    tr.held = Some(Entry {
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
            Some(_) => self.stats.lost = self.stats.lost.wrapping_add(n),
        }
        pend
    }

    /// Push held entries where their queue has room again (every tick:
    /// [`Filler::tick_end`]); `true` when the handler had such a motor
    /// idle.
    fn flush_held<const QM: usize>(&mut self, q: &Queues<QM>) -> bool {
        let mut pend = false;
        let mut any = false;
        for (i, tr) in self.tracks.iter_mut().enumerate() {
            if let Some(h) = tr.held {
                if q.push(i, &h) {
                    tr.held = None;
                    pend |= kick_if_idle(q, i);
                } else {
                    any = true;
                }
            }
        }
        self.held_any = any;
        pend
    }

    /// End of a motion tick: held entries go out as soon as there is room.
    /// `true`: pend the handler.
    #[inline(always)]
    pub fn tick_end<const QM: usize>(&mut self, q: &Queues<QM>) -> bool {
        if self.held_any {
            return self.flush_held(q);
        }
        false
    }

    /// Lock-out: forget held entries (the handler's side is dropped with
    /// [`Player::drop_all`]). Returns the steps forgotten.
    pub fn clear(&mut self) -> u32 {
        let mut n = 0u32;
        for tr in &mut self.tracks {
            if let Some(h) = tr.held.take() {
                n = n.wrapping_add(u32::from(h.steps.unsigned_abs()));
            }
        }
        self.held_any = false;
        n
    }
}

/// After a push for `motor`: if the handler has it idle, bump the kick
/// word; `true`: pend the interrupt (module doc "Arming race").
#[inline(always)]
fn kick_if_idle<const QM: usize>(q: &Queues<QM>, motor: usize) -> bool {
    if q.idle() & (1 << motor) != 0 {
        q.bump_kick();
        return true;
    }
    false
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
    /// A due time at most this far away is waited for in the handler
    /// (spin) instead of armed: below the cost of an exit and re-entry.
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
    /// (exception entry and exit, prologue): added to [`PlayStats::busy`].
    pub overhead: u32,
    /// Device ticks per microsecond (the lateness histogram).
    pub ticks_per_us: u32,
}

impl PlayTiming {
    /// The G0 at an 8 MHz device tick: high and low as `step::emit` (3
    /// ticks, at least 250 ns), DIR setup and hold 1 us, least period 2 us,
    /// spin below 2 us, group 0.5 us, runs of 4 writes, resume after 3 us.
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
            near: us.saturating_mul(2),
            group: us / 2,
            max_pulses: 4,
            resume: us.saturating_mul(3),
            // About 30 + 20 cycles at 8 per tick.
            overhead: 6,
            ticks_per_us: us,
        }
    }

    /// The rules hold together: pulses fit the least period, the resume
    /// gap is above the spin threshold.
    pub const fn valid(&self) -> bool {
        self.high >= 1
            && self.low >= 1
            && self.min_period >= self.high.saturating_add(self.low)
            && self.resume > self.near
            && self.max_pulses >= 1
            && self.group < self.min_period
    }
}

/// Upper edges of the entry-lateness histogram bins in microseconds; the
/// last bin is everything above the last edge.
pub const LATE_EDGES_US: [u32; 5] = [1, 2, 4, 8, 16];
/// Bins of the lateness histogram.
pub const LATE_BINS: usize = LATE_EDGES_US.len() + 1;

/// The handler's statistics (counters since boot, wrapping; maxima since
/// the last reset request).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlayStats {
    /// Handler entries (runs).
    pub entries: u32,
    /// STEP set writes (coincident steps of several motors are one).
    pub pulses: u32,
    /// Motor steps emitted.
    pub steps: u32,
    /// Steps emitted after their sample's window end plus the least period
    /// and the group window (late, not lost).
    pub late_steps: u32,
    /// DIR writes.
    pub dirs: u32,
    /// Runs that returned at the write cap ([`PlayTiming::max_pulses`]).
    pub capped: u32,
    /// Device ticks spent in the handler: each run's own time (entry to
    /// the last statistic) plus [`PlayTiming::overhead`]; the same run time
    /// [`PlayStats::run_max`] is the maximum of, so `busy <= entries *
    /// (run_max + overhead)` over a window.
    pub busy: u32,
    /// Longest run (device ticks).
    pub run_max: u32,
    /// Largest compare-entry lateness (counter at entry minus the armed
    /// instant; device ticks).
    pub late_max: u32,
    /// Compare entries by lateness ([`LATE_EDGES_US`]).
    pub late_hist: [u32; LATE_BINS],
    /// Steps dropped by [`Player::drop_all`] (lock-outs).
    pub dropped: u32,
}

/// [`PlayStats`] for other contexts: written (plain stores, all words in
/// one publish at the end of a run) by the handler only, read anywhere;
/// the maxima restart when a reader asks.
#[derive(Debug, Default)]
pub struct SharedPlayStats {
    words: [AtomicU32; SHARED_WORDS],
    reset_req: AtomicU32,
}

const SHARED_WORDS: usize = 11 + LATE_BINS;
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
            entries: g(0),
            pulses: g(1),
            steps: g(2),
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

    /// A consistent snapshot: the entry count is read before and after;
    /// re-read (at most four times) when a run published in between.
    pub fn read(&self) -> PlayStats {
        let mut s = self.snapshot();
        for _ in 0..4 {
            let s2 = self.snapshot();
            if s2.entries == s.entries {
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
    fn store_busy(&self, v: u32) {
        if let Some(w) = self.words.get(BUSY) {
            w.store(v, Ordering::Relaxed);
        }
    }

    fn publish(&self, s: &PlayStats) {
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
        for (w, x) in self.words.iter().zip(v.iter().chain(s.late_hist.iter())) {
            w.store(*x, Ordering::Relaxed);
        }
    }
}

/// What the handler left behind when it returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The compare is armed.
    Armed(u32),
    /// No motor has anything to play: nothing armed (the filler pends the
    /// interrupt when it queues for an idle motor).
    Idle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Mot {
    /// Nominal time of the next step (integer and Q.16 fraction).
    step_at: u32,
    frac: u32,
    interval: u32,
    /// Steps left in the current entry.
    left: u32,
    end: u32,
    /// Counter at this motor's last STEP set write.
    last: u32,
    has_last: bool,
    /// DIR level on the pin: 0 unknown (first entry writes it), 1, -1.
    dir: i8,
    want: i8,
    dir_pending: bool,
}

/// The event interrupt's state (owned by it).
#[derive(Clone, Copy, Debug)]
pub struct Player<const M: usize> {
    /// Per motor: the next action (a step, or the DIR write while
    /// `dir_pending`); its own array, the scan reads only this.
    due: [u32; M],
    m: [Mot; M],
    bits: [MotorBits; M],
    /// Bit `i`: motor `i` has an action scheduled.
    active: u32,
    t: PlayTiming,
    armed: Option<u32>,
    last_low: u32,
    kick_seen: u32,
    reset_seen: u32,
    late_edges: [u32; LATE_EDGES_US.len()],
    /// Statistics (kept when `service` runs with `STATS`; `busy` always).
    pub stats: PlayStats,
}

impl<const M: usize> Player<M> {
    /// Every motor idle, DIR unknown.
    pub const fn new(bits: [MotorBits; M], t: PlayTiming) -> Self {
        const { assert!(M <= MAX_MOTORS) };
        let mut late_edges = [0u32; LATE_EDGES_US.len()];
        let mut i = 0;
        while i < late_edges.len() {
            #[allow(clippy::indexing_slicing)]
            {
                late_edges[i] = LATE_EDGES_US[i].saturating_mul(t.ticks_per_us);
            }
            i = i.wrapping_add(1);
        }
        Self {
            due: [0; M],
            m: [Mot {
                step_at: 0,
                frac: 0,
                interval: 0,
                left: 0,
                end: 0,
                last: 0,
                has_last: false,
                dir: 0,
                want: 0,
                dir_pending: false,
            }; M],
            bits,
            active: 0,
            t,
            armed: None,
            last_low: 0,
            kick_seen: 0,
            reset_seen: 0,
            late_edges,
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
        }
    }

    /// Motors with an action scheduled (bit per motor).
    pub const fn active(&self) -> u32 {
        self.active
    }

    /// Steps not yet emitted that the handler holds (taken entries).
    pub fn holding(&self) -> u32 {
        self.m.iter().fold(0, |a, m| a.wrapping_add(m.left))
    }

    /// The instant armed, if any.
    pub const fn armed(&self) -> Option<u32> {
        self.armed
    }

    /// Lock-out (the caller has the interrupt masked; it runs no further
    /// entry before this returns): drop every step not yet emitted, the
    /// taken entries and the queued ones. DIR stays as it is on the pins.
    /// Returns the steps dropped.
    pub fn drop_all<const QM: usize>(&mut self, q: &Queues<QM>) -> u32 {
        let mut n = 0u32;
        for (i, m) in self.m.iter_mut().enumerate() {
            n = n.wrapping_add(m.left);
            m.left = 0;
            m.dir_pending = false;
            while let Some(e) = q.pop(i) {
                n = n.wrapping_add(u32::from(e.steps.unsigned_abs()));
            }
        }
        self.active = 0;
        self.armed = None;
        q.set_idle(all_bits(M));
        self.stats.dropped = self.stats.dropped.wrapping_add(n);
        n
    }

    /// The handler body: play what is due, return with the compare armed
    /// for the earliest motor or idle. `STATS`: keep and publish
    /// [`Player::stats`]; without it only the busy time is published (the
    /// motion tick's overrun guard takes the preemptions out of its cost).
    #[inline(always)]
    pub fn service<const STATS: bool, const QM: usize, IO: StepIo>(
        &mut self,
        q: &Queues<QM>,
        io: &mut IO,
        shared: &SharedPlayStats,
    ) -> Outcome {
        let entry = io.now();
        if STATS {
            let req = shared.reset_req.load(Ordering::Relaxed);
            if req != self.reset_seen {
                self.reset_seen = req;
                self.stats.run_max = 0;
                self.stats.late_max = 0;
            }
            if let Some(a) = self.armed {
                let late = entry.wrapping_sub(a);
                // A pend (or a spurious entry) before the instant: not a
                // compare entry.
                if (late as i32) >= 0 {
                    self.note_late(late);
                }
            }
        }
        self.armed = None;
        let out = self.run::<STATS, QM, IO>(q, io);
        // One measurement for the busy total and the maximum.
        let run = io.now().wrapping_sub(entry);
        self.stats.busy = self
            .stats
            .busy
            .wrapping_add(run.wrapping_add(self.t.overhead));
        if STATS {
            self.stats.entries = self.stats.entries.wrapping_add(1);
            if run > self.stats.run_max {
                self.stats.run_max = run;
            }
            shared.publish(&self.stats);
        } else {
            shared.store_busy(self.stats.busy);
        }
        out
    }

    /// One run: refill idle motors (after a kick), then events until the
    /// next one is not near, at most [`PlayTiming::max_pulses`] writes.
    /// One pass over the motors per event: it collects the motors due
    /// (within `group`: DIR writes at once, STEP bits into one word) and
    /// the earliest of the others; the pulsed motors' next due times are
    /// folded in after the pulse.
    #[inline(always)]
    fn run<const STATS: bool, const QM: usize, IO: StepIo>(
        &mut self,
        q: &Queues<QM>,
        io: &mut IO,
    ) -> Outcome {
        let all = all_bits(M);
        let kick = q.kick.load(Ordering::Acquire);
        if kick != self.kick_seen {
            self.kick_seen = kick;
            self.refill::<STATS, QM>(q);
        }
        let group = self.t.group as i32;
        let mut pulses = 0u32;
        let out = loop {
            if self.active == 0 {
                io.disarm();
                break Outcome::Idle;
            }
            let now = io.now();
            // The scan: one load, subtract and compare per active motor.
            let mut next = i32::MAX;
            let mut hit = 0u32;
            let mut a = self.active;
            let mut i = 0usize;
            while a != 0 {
                if a & 1 != 0 {
                    let d = self
                        .due
                        .get(i)
                        .map_or(i32::MAX, |x| x.wrapping_sub(now) as i32);
                    if d > group {
                        next = next.min(d);
                    } else {
                        hit |= 1 << i;
                    }
                }
                a >>= 1;
                i = i.wrapping_add(1);
            }
            let mut set = 0u32;
            let mut pulsed = 0u32;
            let mut h = hit;
            let mut i = 0usize;
            while h != 0 {
                if h & 1 != 0
                    && let (Some(m), Some(b)) = (self.m.get_mut(i), self.bits.get(i))
                {
                    if m.dir_pending {
                        // DIR: its hold after the last edge is in `due`.
                        io.dir_word(
                            usize::from(b.dir_port),
                            if m.want > 0 { b.dir_fwd } else { b.dir_rev },
                        );
                        let w = io.now();
                        m.dir = m.want;
                        m.dir_pending = false;
                        let mut due = later(
                            m.step_at,
                            w.wrapping_add(self.t.dir_setup).wrapping_add(self.t.group),
                        );
                        if m.has_last {
                            due = later(
                                due,
                                m.last
                                    .wrapping_add(self.t.min_period)
                                    .wrapping_add(self.t.group),
                            );
                        }
                        if let Some(x) = self.due.get_mut(i) {
                            *x = due;
                        }
                        next = next.min(due.wrapping_sub(now) as i32);
                        if STATS {
                            self.stats.dirs = self.stats.dirs.wrapping_add(1);
                        }
                    } else {
                        set |= b.step;
                        pulsed |= 1 << i;
                    }
                }
                h >>= 1;
                i = i.wrapping_add(1);
            }
            if set != 0 {
                // Low time since the last falling edge (an unsigned age: a
                // falling edge 2^31 ticks or more ago is old, not ahead),
                // then the pulse.
                if io.now().wrapping_sub(self.last_low) < self.t.low {
                    io.wait_until(self.last_low.wrapping_add(self.t.low));
                }
                io.step_word(set);
                let s = io.now();
                io.wait_until(s.wrapping_add(self.t.high));
                io.step_word(set.rotate_left(16));
                self.last_low = io.now();
                pulses = pulses.wrapping_add(1);
                if STATS {
                    self.stats.pulses = self.stats.pulses.wrapping_add(1);
                }
                let mut i = 0usize;
                while pulsed != 0 {
                    if pulsed & 1 != 0 {
                        self.advance::<STATS, QM>(q, i, s);
                        if self.active & (1 << i) != 0
                            && let Some(d) = self.due.get(i)
                        {
                            next = next.min(d.wrapping_sub(now) as i32);
                        }
                    }
                    pulsed >>= 1;
                    i = i.wrapping_add(1);
                }
                if self.active == 0 {
                    io.disarm();
                    break Outcome::Idle;
                }
            }
            let at = now.wrapping_add(next as u32);
            if (at.wrapping_sub(io.now()) as i32) > self.t.near as i32 {
                io.arm(at);
                // Still ahead after the write: the match will come.
                if (at.wrapping_sub(io.now()) as i32) > 0 {
                    self.armed = Some(at);
                    break Outcome::Armed(at);
                }
                io.disarm();
            }
            if pulses >= self.t.max_pulses {
                if STATS {
                    self.stats.capped = self.stats.capped.wrapping_add(1);
                }
                break self.yield_at(io, at);
            }
            io.wait_until(at);
        };
        q.set_idle(all & !self.active);
        out
    }

    /// Take entries for motors without an action.
    #[inline(always)]
    fn refill<const STATS: bool, const QM: usize>(&mut self, q: &Queues<QM>) {
        for i in 0..M {
            if self.active & (1 << i) == 0
                && let Some(e) = q.pop(i)
            {
                self.start::<STATS>(i, e);
            }
        }
    }

    /// Return with the next entry armed `resume` from now (or at `at`
    /// when later): the cap of one run.
    #[inline(always)]
    fn yield_at<IO: StepIo>(&mut self, io: &mut IO, due: u32) -> Outcome {
        let mut at = io.now().wrapping_add(self.t.resume);
        if (due.wrapping_sub(at) as i32) > 0 {
            at = due;
        }
        io.arm(at);
        if (at.wrapping_sub(io.now()) as i32) <= 0 {
            io.pend();
        }
        self.armed = Some(at);
        Outcome::Armed(at)
    }

    /// Motor `i` stepped at `s`: the next step of its entry, or its next
    /// entry, or idle.
    #[inline(always)]
    fn advance<const STATS: bool, const QM: usize>(&mut self, q: &Queues<QM>, i: usize, s: u32) {
        let Some(m) = self.m.get_mut(i) else {
            return;
        };
        m.last = s;
        m.has_last = true;
        m.left = m.left.wrapping_sub(1);
        if STATS {
            self.stats.steps = self.stats.steps.wrapping_add(1);
            if (s.wrapping_sub(m.end) as i32) > 0 {
                self.stats.late_steps = self.stats.late_steps.wrapping_add(1);
            }
        }
        if m.left != 0 {
            let f = m.frac.wrapping_add(m.interval & 0xFFFF);
            m.step_at = m
                .step_at
                .wrapping_add(m.interval >> 16)
                .wrapping_add(f >> 16);
            m.frac = f & 0xFFFF;
            let due = later(
                m.step_at,
                s.wrapping_add(self.t.min_period).wrapping_add(self.t.group),
            );
            if let Some(x) = self.due.get_mut(i) {
                *x = due;
            }
            return;
        }
        match q.pop(i) {
            Some(e) => self.start::<STATS>(i, e),
            None => self.active &= !(1 << i),
        }
    }

    /// Motor `i` begins entry `e`.
    #[inline(always)]
    fn start<const STATS: bool>(&mut self, i: usize, e: Entry) {
        let t = self.t;
        let Some(m) = self.m.get_mut(i) else {
            return;
        };
        let dir: i8 = if e.steps > 0 { 1 } else { -1 };
        m.step_at = e.first;
        m.frac = u32::from(e.frac);
        m.interval = e.interval;
        // Late: past the window by more than the spacing rules alone can
        // push a step (the least period plus the group window).
        m.end = e.end.wrapping_add(t.min_period).wrapping_add(t.group);
        m.left = u32::from(e.steps.unsigned_abs());
        if m.left == 0 {
            return;
        }
        // The last step counts for the spacing and DIR rules only when it
        // is recent (within 2^30 ticks, 134 s at 8 MHz, of the entry's
        // first step, either side: a late entry starts before it): a stale
        // time would compare as ahead after the counter wrapped.
        if m.has_last && (e.first.wrapping_sub(m.last) as i32).unsigned_abs() >= 1 << 30 {
            m.has_last = false;
        }
        let mut due;
        if dir != m.dir {
            // DIR its own action: setup before the first step, hold after
            // the last one.
            m.want = dir;
            m.dir_pending = true;
            due = e.first.wrapping_sub(t.dir_setup);
            if m.has_last {
                due = later(due, m.last.wrapping_add(t.dir_hold).wrapping_add(t.group));
            }
        } else {
            due = e.first;
            if m.has_last {
                due = later(due, m.last.wrapping_add(t.min_period).wrapping_add(t.group));
            }
        }
        if let Some(x) = self.due.get_mut(i) {
            *x = due;
        }
        self.active |= 1 << i;
    }

    fn note_late(&mut self, late: u32) {
        self.stats.late_max = self.stats.late_max.max(late);
        let mut bin = LATE_EDGES_US.len();
        for (i, e) in self.late_edges.iter().enumerate() {
            if late <= *e {
                bin = i;
                break;
            }
        }
        if let Some(h) = self.stats.late_hist.get_mut(bin) {
            *h = h.wrapping_add(1);
        }
    }
}

/// The later of two device ticks (wrapping, within 2^31 of each other).
#[inline(always)]
const fn later(a: u32, b: u32) -> u32 {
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

/// The G0B1's costs at 64 MHz, 8 cycles per device tick, ESTIMATED
/// (PROPOSED until hardware test #169 measures them) from QEMU instruction
/// counts of `fw/step-time-bench` (ksk-3kkc, interval mechanism) at 1.5
/// cycles per instruction (code and data in SRAM) plus about 30 cycles of
/// exception entry and exit: one step event with four motors active 327
/// instructions (65 device ticks; one motor alone 285, 57); each further
/// motor stepping in the same write about 94 (18); the fill of one sample
/// about 160 at a kept reciprocal, 280 after a Newton step (30 and 52:
/// 40 taken for a print's mix); `other`: the four-motor print mix's whole
/// tick (typical 290) minus its placement (median 104), as measured on
/// hardware in round B.
pub const G0_COST: IntervalCost = IntervalCost {
    entry: 65,
    pulse: 18,
    fill: 40,
    other: 190,
};

/// The G0B1 at 10 kHz (800 device ticks per motion tick): the handler
/// takes at most 1/2 of the core, the whole tick at most 7/8 (the overrun
/// guard's window rule), least step period from [`PlayTiming::for_tick`]
/// at 8 MHz (2 us). PROPOSED.
pub const fn g0_timed(motors: u32) -> Limits {
    Limits::derive(G0_COST, motors, 800, 4, 7, 16)
}

#[cfg(test)]
#[path = "step_interval_tests.rs"]
mod tests;
