// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The per-step timing pieces every precise step output shares
//! (`docs/motion.md` "Step output"): `precise-ring` on the STM32
//! (`crate::step_event_ring`, `crate::motor_group`), `precise-dma` on the
//! H7 (`crate::step_ring`) and `precise-pio` on the RP2040
//! (`crate::pio_run`).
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
//! (first step time, interval, count with direction, window end), made by
//! the motion tick ([`Filler::entry`], O(1) per motor and sample, no
//! per-step work); each output turns entries into its own events.
//!
//! Pieces, all `no_std`, no allocation, no panics:
//!
//! * [`Chord`], [`Recip`]: the sample's start fraction and increment in
//!   Q.24, and the reciprocal `1 / d1` maintained incrementally (kept,
//!   one Newton step, a division reseed; below `d1 = 2^-8` step per tick a
//!   division per sample, at most one step there).
//! * [`Entry`], [`Filler`]: one sample's steps, and the motion tick's
//!   per-motor reciprocal state that makes them.
//! * [`MotorBits`], [`StepIo`]: a motor's BSRR words and the small I/O
//!   trait the event interrupt's player drives (counter, compare, BSRR
//!   words), so host tests and the simulator run the same code on a
//!   virtual counter.
//! * [`PlayTiming`]: the pulse, DIR and spacing rules at a device tick.
//! * [`PlayStats`], [`SharedPlayStats`]: the player's statistics.
//! * [`EventIrqStop`]: the step event interrupt's life (boot order).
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

use core::sync::atomic::{AtomicU8, AtomicU32, Ordering};

/// Fixed-point bits of [`Chord`] and of the reciprocal (Q.24).
pub const CHORD_BITS: u32 = 24;
const ONE: u32 = 1 << CHORD_BITS;
/// Evaluation lead of a precise output, in motion ticks: samples are
/// evaluated this many motion ticks before their instant. Two: the window
/// of a sample evaluated in a punctual tick starts one to two periods
/// ahead, so a motion tick entered up to one period late (seen: about
/// 50 us of 100 at 10 kHz in bad cases; the G0 now ticks at 5 kHz, 200
/// us) still queues its entries before their first step is due.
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

/// One sample's steps for one motor: the player emits `|steps|` steps,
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

// ------------------------------------------------------------ filler

/// One motor's reciprocal state: how [`Recip::update`] went, per motor
/// sample with a new `|d1|` ([`FillStats::recip`] index), and the slow
/// path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Track {
    recip: Recip,
    /// `|d1|` the reciprocal and `interval` belong to (0: none yet).
    d: u32,
    /// Q.16 device ticks per step at `d`.
    interval: u32,
    slow: bool,
}

/// The fill statistics of a precise output (device-local; counters
/// wrap): the timing page's step-fill words. [`Filler`] keeps `recip`;
/// the output that owns the filler fills the rest (`precise-ring`: its
/// merger's counts, `precise_ring::TimedOut::stats`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FillStats {
    /// Entries made (motor samples with steps).
    pub entries: u32,
    /// Steps handed to the output.
    pub steps: u32,
    /// Reciprocal kept / Newton / reseeded / slow path (per sample with a
    /// changed `|d1|`).
    pub recip: [u32; 4],
    /// Output-defined (`precise-ring`: events moved later for the ring's
    /// order).
    pub held: u32,
    /// Output-defined (`precise-ring`: coarsened ticks).
    pub merged: u32,
    /// Steps that could not be handed over: the count would be wrong, the
    /// board latches `InternalError`.
    pub lost: u32,
    /// Output-defined high-water marks (`precise-ring`: most events in
    /// one tick, most events in the ring).
    pub queue_max: [u8; MAX_MOTORS],
}

/// The motion tick's side: one [`Entry`] per motor sample with steps.
#[derive(Clone, Copy, Debug)]
pub struct Filler<const M: usize> {
    /// Device ticks per motion tick.
    t: u32,
    tracks: [Track; M],
    /// Statistics (the reciprocal's kinds; the caller keeps the rest).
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
            }; M],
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
    /// The counter bits [`StepIo::now_short`] returns, `2^k - 1`; the
    /// default, the whole counter, leaves the precise-ring player's code
    /// as without the hook. A smaller mask (the STM32F103's 16 bits): the
    /// player reads the whole counter once per entry and times everything
    /// inside a run from [`StepIo::now_short`]
    /// (`crate::step_event_ring::extend_short`); the compare is then
    /// that many bits wide too ([`StepIo::arm`] matches the low bits).
    const SHORT_MASK: u32 = u32::MAX;
    /// The low [`StepIo::SHORT_MASK`] bits of the counter [`StepIo::now`]
    /// reads, cheaper where the whole counter takes several reads (the
    /// F103's cascaded TIM2/TIM3: one load of TIM2 instead of three and a
    /// retry rule). The default is [`StepIo::now`].
    #[inline(always)]
    fn now_short(&self) -> u32 {
        self.now()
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
    /// The same for a compare armed by the motion tick for an idle
    /// player (at least `lead`).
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

/// Statistics levels of the player's `service`
/// (`crate::step_event_ring::RingPlayer::service`): the busy total only (every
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
    /// Steps dropped by the player's `drop_all` (lock-outs).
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

/// The later of two device ticks (wrapping, within 2^31 of each other).
#[inline(always)]
pub(crate) const fn later(a: u32, b: u32) -> u32 {
    if (b.wrapping_sub(a) as i32) > 0 { b } else { a }
}

// ------------------------------------------------------------ event interrupt

/// The step event interrupt's life on the precise-ring output, in boot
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
/// the ring would sit unplayed (the line is masked) while fw-core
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

/// Device ticks per motion tick of a G0 precise-ring build: 5 kHz at the
/// 8 MHz device tick (user decision 2026-11-30, replacing 10 kHz).
pub const G0_RING_PERIOD: u32 = 1600;

#[cfg(test)]
#[path = "step_interval_tests.rs"]
mod tests;
