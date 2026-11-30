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
//!   S = 100 x 1 us, budget 30; the H723 playback: S = 50 x 1 us).
//! * [`Table`] / [`Frame`]: the G0 event scheme's per-tick event frames
//!   (set word per slot, occupancy bitmap, DIR words per port, a burst
//!   tail, a `ready` flag), a ring of `R` frames shared by the filler
//!   (motion context) and the [`Player`] (the event interrupt, round B).
//! * [`Filler`]: the motion context's side: places every sample of a
//!   motion tick into the frames (merging, budget with coarser grids,
//!   spacing and DIR clamps, the late-fill rule), seals frames, clears
//!   them on halt.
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

/// Below this `|d1|` (Q.24, 2^-8 step per tick) the reciprocal does not
/// fit 32 bits: slow path (one division per step, at most one step per
/// sample).
pub const SLOW_D1: u32 = 1 << 16;
const RECIP_ONE: u64 = 1 << 48;
/// Residual (of 2^48) below which the reciprocal is kept: 2^-16.
const KEEP: u64 = 1 << 32;
/// Residual below which one Newton step is enough: 2^-6 (after it the
/// relative error is at most 2^-12 plus rounding).
const NEWTON: u64 = 1 << 42;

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

/// `2^48 / d`: the reciprocal of a Q.24 increment in Q.24 motion ticks
/// per step, maintained across samples.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Recip {
    inv: u32,
}

impl Recip {
    /// The reciprocal for `d` (Q.24, magnitude), updated from the last
    /// one. `None` on the slow path.
    #[inline]
    pub fn update(&mut self, d: u32) -> (Option<u32>, RecipKind) {
        if d <= SLOW_D1 {
            return (None, RecipKind::Slow);
        }
        let r = wide_mul(d, self.inv);
        let (e, neg) = if r >= RECIP_ONE {
            (r.wrapping_sub(RECIP_ONE), false)
        } else {
            (RECIP_ONE.wrapping_sub(r), true)
        };
        if e <= KEEP {
            return (Some(self.inv), RecipKind::Kept);
        }
        if e <= NEWTON {
            // inv' = inv - inv * e / 2^48, e < 2^42: (e >> 16) < 2^26.
            let c = (wide_mul((e >> 16) as u32, self.inv) >> 32) as u32;
            self.inv = if neg {
                self.inv.saturating_add(c)
            } else {
                self.inv.saturating_sub(c)
            };
            return (Some(self.inv), RecipKind::Newton);
        }
        // d > 2^16: the quotient is below 2^32.
        self.inv = RECIP_ONE.checked_div(u64::from(d)).unwrap_or(0) as u32;
        (Some(self.inv), RecipKind::Reseed)
    }

    /// The current value (0 before the first update).
    pub const fn value(&self) -> u32 {
        self.inv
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
    let (inv, kind) = if n == 0 {
        (None, RecipKind::Kept)
    } else {
        recip.update(d)
    };
    let u1 = match inv {
        Some(inv) => (wide_mul(x1, inv) >> CHORD_BITS).min(u64::from(ONE)) as u32,
        None if d == 0 => ONE,
        None => (u64::from(x1) << CHORD_BITS)
            .checked_div(u64::from(d))
            .unwrap_or(0)
            .min(u64::from(ONE)) as u32,
    };
    // u1 <= 2^24, s <= 255: the product fits 32 bits.
    let pos = u1.wrapping_mul(s) >> (CHORD_BITS - SLOT_BITS);
    let inc = match inv {
        Some(inv) if inv < ONE => inv.wrapping_mul(s) >> (CHORD_BITS - SLOT_BITS),
        _ => u32::MAX,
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
    /// Most step events per frame before the fill merges on a coarser
    /// grid (`u16::MAX`: no budget).
    pub budget: u16,
    /// Least slots between two steps of one motor on the precise path
    /// (the coarse path packs them one slot apart).
    pub gap: u16,
}

impl Grid {
    /// G0B1 at 10 kHz: 100 slots of 1 us (8 device ticks), about 30 events
    /// per tick (proposal section 8 answer 4), two-slot spacing.
    pub const G0_10KHZ: Grid = Grid {
        slots: 100,
        slot_ticks: 8,
        budget: 30,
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
pub struct Frame<const S: usize, const T: usize, const DP: usize> {
    set: [AtomicU32; S],
    map: [AtomicU32; MAP_WORDS],
    dir: [AtomicU32; DP],
    tail: [AtomicU32; T],
    tail_len: AtomicU32,
    start: AtomicU32,
    ready: AtomicU32,
}

impl<const S: usize, const T: usize, const DP: usize> Frame<S, T, DP> {
    const fn new() -> Self {
        Self {
            set: [const { AtomicU32::new(0) }; S],
            map: [const { AtomicU32::new(0) }; MAP_WORDS],
            dir: [const { AtomicU32::new(0) }; DP],
            tail: [const { AtomicU32::new(0) }; T],
            tail_len: AtomicU32::new(0),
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
    }

    fn occupied(&self, slot: usize) -> bool {
        self.word(slot) != 0
    }

    /// OR `mask` (non-zero) into `slot`; returns whether a new event was
    /// created. A slot is occupied exactly when its word is non-zero.
    #[inline(always)]
    fn put(&self, slot: usize, mask: u32) -> bool {
        let Some(x) = self.set.get(slot) else {
            return false;
        };
        let old = x.load(Ordering::Relaxed);
        x.store(old | mask, Ordering::Relaxed);
        if old != 0 {
            return false;
        }
        if let Some(m) = self.map.get(slot >> 5) {
            let v = m.load(Ordering::Relaxed);
            m.store(v | (1 << (slot & 31)), Ordering::Relaxed);
        }
        true
    }

    fn word(&self, slot: usize) -> u32 {
        self.set.get(slot).map_or(0, |x| x.load(Ordering::Relaxed))
    }

    /// Put `mask` into the first tail round at or after the frame's
    /// rounds where none of its bits is set yet (a motor's steps never
    /// share a round). `false`: the tail is full (the step is lost; the
    /// caller counts it, which latches a fault).
    fn push_tail(&self, mask: u32) -> bool {
        let n = self.tail_len.load(Ordering::Relaxed) as usize;
        // The first round without one of these bits: tails of different
        // motors share rounds, one motor's never do.
        for (r, x) in self.tail.iter().enumerate() {
            let w = x.load(Ordering::Relaxed);
            if w & mask == 0 {
                x.store(w | mask, Ordering::Relaxed);
                if r >= n {
                    self.tail_len
                        .store(r.wrapping_add(1) as u32, Ordering::Relaxed);
                }
                return true;
            }
        }
        false
    }

    /// Events (occupied slots) in this frame: the bitmap's population
    /// count (software: the M0+ has no POPCNT; computed only for the
    /// budget check, not per step).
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

/// The event table: a ring of `R` frames (`R` a power of two), `S` slot
/// words each, a burst tail of `T` rounds, `DP` DIR ports.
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
            assert!(R.is_power_of_two() && R <= 8 && S <= MAX_SLOTS);
        }
        Self {
            frames: [const { Frame::new() }; R],
            playing: AtomicU32::new(0),
        }
    }

    fn frame(&self, abs: u32) -> Option<&Frame<S, T, DP>> {
        // R is a power of two (checked by the filler).
        self.frames.get((abs as usize) & R.wrapping_sub(1))
    }

    /// Start tick of frame `abs` if it is sealed (not yet played): lets a
    /// handler (or a simulated player) look before [`Player::begin`].
    pub fn sealed_start(&self, abs: u32) -> Option<u32> {
        let f = self.frame(abs)?;
        if f.ready.load(Ordering::Acquire) == 0 {
            return None;
        }
        Some(f.start.load(Ordering::Relaxed))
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
    /// Reciprocal kept / Newton / reseeded / slow path (per motor sample).
    pub recip: [u32; 4],
    /// Fills that needed a coarser grid to stay within the budget.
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
    /// Slot of the last placed step, relative to the base frame.
    last: i32,
    /// Direction of the last step: 0 none yet, 1 forward, -1 backward.
    dir: i8,
    recip: Recip,
}

const NEVER: i32 = i32::MIN / 4;

impl Track {
    const fn new() -> Self {
        Self {
            last: NEVER,
            dir: 0,
            recip: Recip { inv: 0 },
        }
    }
}

/// Where a step goes: frame offset from the base and slot, or the tail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Slot(i32),
    Tail(i32, u32),
}

const fn levels_of(slots: u16) -> u32 {
    let mut g = 1u32;
    let mut n = 0u32;
    while g < slots as u32 {
        g <<= 1;
        n = n.wrapping_add(1);
    }
    n.wrapping_add(1)
}

/// The common-case placement of one sample (see `place_job`): per step
/// the crossing add, a max with the spacing, a min with the room left,
/// the frame boundary test, the word OR (and the bitmap bit for a new
/// event). Returns the last slot. Out of line so its few values stay in
/// registers.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn fast_fill<const R: usize, const S: usize, const T: usize, const DP: usize>(
    table: &Table<R, S, T, DP>,
    cross: Crossings,
    off: i32,
    mut prev: i32,
    mut cap: i32,
    gap: i32,
    s: i32,
    base: u32,
    mask: u32,
) -> i32 {
    let mut fend = s;
    let mut f = base;
    let mut frame = table.frame(f);
    for p in cross {
        let ideal = off.wrapping_add(p as i32) >> SLOT_BITS;
        let k = ideal.max(prev.wrapping_add(gap)).min(cap);
        cap = cap.wrapping_add(gap);
        while k >= fend {
            fend = fend.wrapping_add(s);
            f = f.wrapping_add(1);
            frame = table.frame(f);
        }
        if let Some(fr) = frame {
            fr.put(k.wrapping_sub(fend).wrapping_add(s) as usize, mask);
        }
        prev = k;
    }
    prev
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

/// The motion context's side of the timed output for `M` motors.
pub struct Filler<const M: usize> {
    grid: Grid,
    bits: [MotorBits; M],
    tracks: [Track; M],
    /// Absolute number of the base frame (the oldest unsealed).
    base: u32,
    /// Coarser merge levels ([`Filler::levels`]), from the grid.
    levels: u32,
    /// Device tick at which the base frame starts.
    base_tick: u32,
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
        Some(Self {
            grid,
            bits,
            tracks: [const { Track::new() }; M],
            base: 0,
            base_tick: start,
            levels: levels_of(grid.slots),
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
    /// it is negative).
    pub fn slot_q16(&self, tick: u32) -> i32 {
        let dt = tick.wrapping_sub(self.base_tick) as i32;
        let st = self.grid.slot_ticks.max(1);
        if st.is_power_of_two() {
            // A shift (the firmware's 8-tick slot): no division.
            let sh = st.trailing_zeros();
            let v = if sh <= SLOT_BITS {
                i64::from(dt) << SLOT_BITS.wrapping_sub(sh)
            } else {
                i64::from(dt) >> sh.wrapping_sub(SLOT_BITS)
            };
            v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
        } else {
            (i64::from(dt) << SLOT_BITS)
                .checked_div(i64::from(st))
                .unwrap_or(0)
                .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
        }
    }

    fn frames_ahead<const R: usize, const S: usize, const T: usize, const DP: usize>(
        &self,
        table: &Table<R, S, T, DP>,
    ) -> i32 {
        // Frames from the base the ring may hold: R minus the frames the
        // player has not finished yet (the playing one and sealed ones).
        // 0: the ring is full (the player is R - 1 or more frames late);
        // nothing may be written, the fill refuses and latches.
        let playing = table.playing.load(Ordering::Acquire);
        let behind = self.base.wrapping_sub(playing) as i32;
        (R as i32).saturating_sub(behind.clamp(0, R as i32))
    }

    /// Place every sample of one motion tick (`jobs`, in evaluation order).
    /// `now`: the device tick at the fill (steps are never placed before
    /// it plus one slot: the late-fill rule). Every step of every job is
    /// placed (count exact); see [`Stats`] for what had to give.
    pub fn fill<const R: usize, const S: usize, const T: usize, const DP: usize>(
        &mut self,
        table: &Table<R, S, T, DP>,
        jobs: &[Job],
        now: u32,
    ) {
        let s = i32::from(self.grid.slots);
        let earliest = (self.slot_q16(now) >> SLOT_BITS).saturating_add(1).max(0);
        // At most 8 frames of at most 128 slots.
        let ahead = self.frames_ahead(table);
        let limit = ahead.wrapping_mul(s).wrapping_sub(1);
        // Budget: a cheap bound first (existing events plus every step);
        // only when it fails, count exactly per level.
        let budget = u32::from(self.grid.budget);
        let total: u32 = jobs
            .iter()
            .fold(0u32, |a, j| a.saturating_add(j.steps.unsigned_abs()));
        if total == 0 {
            return;
        }
        if ahead == 0 {
            // The player holds every frame: writing would alias one it has
            // not played. Refuse; the count is wrong now, so latch.
            self.stats.lost = self.stats.lost.saturating_add(total);
            return;
        }
        let mut level = 0u32;
        if budget != u32::from(u16::MAX)
            && total > budget.saturating_sub(self.worst_events(table, jobs))
        {
            // At most two counting passes: as placed, then the grid whose
            // cells per frame are at most half the budget; else the burst.
            if !self.fits(table, jobs, earliest, limit, 0) {
                let mut g = 1u32;
                let mut l = 0u32;
                let want = (2 * u32::from(self.grid.slots)).div_ceil(budget.max(1));
                while g < want && l < self.levels() {
                    g <<= 1;
                    l = l.wrapping_add(1);
                }
                level = if l < self.levels() && self.fits(table, jobs, earliest, limit, l) {
                    l
                } else {
                    self.levels()
                };
                self.stats.merged = self.stats.merged.wrapping_add(1);
            }
        }
        let mut tracks = self.tracks;
        let mut stats = self.stats;
        let mut lost = 0u32;
        for j in jobs {
            self.place_job(
                Some(table),
                &mut tracks,
                &mut stats,
                j,
                earliest,
                limit,
                level,
                |f, p, mask| {
                    let Some(frame) = table.frame(f) else { return };
                    match p {
                        Place::Slot(k) => {
                            frame.put(k as usize, mask);
                        }
                        Place::Tail(..) => {
                            if !frame.push_tail(mask) {
                                lost = lost.wrapping_add(1);
                            }
                        }
                    }
                },
                |f, port, word| {
                    if let Some(d) = table.frame(f).and_then(|fr| fr.dir.get(usize::from(port))) {
                        let v = d.load(Ordering::Relaxed);
                        d.store(v | word, Ordering::Relaxed);
                    }
                },
            );
        }
        self.tracks = tracks;
        self.stats = stats;
        self.stats.lost = self.stats.lost.wrapping_add(lost);
    }

    /// Most events in a frame the fill may still write (popcount; only
    /// when a budget applies and the fill has steps).
    fn worst_events<const R: usize, const S: usize, const T: usize, const DP: usize>(
        &self,
        table: &Table<R, S, T, DP>,
        jobs: &[Job],
    ) -> u32 {
        // Only the frames the jobs' windows touch (two, typically).
        let s = i32::from(self.grid.slots);
        let (mut lo, mut hi) = (i32::MAX, 0i32);
        for j in jobs {
            let w = (self.slot_q16(j.at) >> SLOT_BITS).max(0);
            lo = lo.min(w);
            hi = hi.max(w.wrapping_add(s));
        }
        let (a, _) = split(lo.min(hi), s);
        let (b, _) = split(hi, s);
        let n = (self.frames_ahead(table) as u32).min(b.wrapping_add(1));
        let mut worst = 0;
        let mut k = a;
        while k < n {
            if let Some(f) = table.frame(self.base.wrapping_add(k)) {
                worst = worst.max(f.events());
            }
            k = k.wrapping_add(1);
        }
        worst
    }

    /// Number of coarser levels: 2, 4, .. slots up to the whole tick, then
    /// the burst (one slot apart).
    fn levels(&self) -> u32 {
        self.levels
    }

    /// Whether placing `jobs` at `level` keeps every frame within budget.
    fn fits<const R: usize, const S: usize, const T: usize, const DP: usize>(
        &self,
        table: &Table<R, S, T, DP>,
        jobs: &[Job],
        earliest: i32,
        limit: i32,
        level: u32,
    ) -> bool {
        let mut tracks = self.tracks;
        let mut stats = self.stats;
        // New occupancy per frame offset (up to R frames).
        let mut scratch = [[0u32; MAP_WORDS]; 8];
        let mut new = [0u32; 8];
        let base = self.base;
        for j in jobs {
            self.place_job(
                None::<&Table<R, S, T, DP>>,
                &mut tracks,
                &mut stats,
                j,
                earliest,
                limit,
                level,
                |f, p, _| {
                    let Place::Slot(k) = p else { return };
                    let off = f.wrapping_sub(base) as usize;
                    let (Some(sc), Some(nw)) = (scratch.get_mut(off), new.get_mut(off)) else {
                        return;
                    };
                    let k = k as usize;
                    let occupied = table.frame(f).is_some_and(|fr| fr.occupied(k));
                    if let Some(w) = sc.get_mut(k / 32)
                        && *w & (1 << (k % 32)) == 0
                        && !occupied
                    {
                        *w |= 1 << (k % 32);
                        *nw = nw.wrapping_add(1);
                    }
                },
                |_, _, _| {},
            );
        }
        let budget = u32::from(self.grid.budget);
        new.iter().enumerate().all(|(off, n)| {
            let have = table
                .frame(base.wrapping_add(off as u32))
                .map_or(0, Frame::events);
            *n == 0 || have.saturating_add(*n) <= budget
        })
    }

    /// Place one job's steps; `put(frame, place, mask)` and
    /// `dir(frame, port, word)` receive the result.
    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn place_job<
        const R: usize,
        const S: usize,
        const T: usize,
        const DP: usize,
        P: FnMut(u32, Place, u32),
        D: FnMut(u32, u8, u32),
    >(
        &self,
        table: Option<&Table<R, S, T, DP>>,
        tracks: &mut [Track; M],
        stats: &mut Stats,
        j: &Job,
        earliest: i32,
        limit: i32,
        level: u32,
        mut put: P,
        mut dir: D,
    ) {
        let n = j.steps.unsigned_abs();
        let (Some(t), Some(b)) = (
            tracks.get_mut(usize::from(j.motor)),
            self.bits.get(usize::from(j.motor)),
        ) else {
            return;
        };
        if n == 0 {
            return;
        }
        let s = i32::from(self.grid.slots);
        let gap = i32::from(self.grid.gap);
        let off = self.slot_q16(j.at);
        let (cross, kind) = crossings(j.chord, j.steps, self.grid.slots, &mut t.recip);
        if let Some(c) = stats.recip.get_mut(kind as usize) {
            *c = c.wrapping_add(1);
        }
        stats.steps = stats.steps.wrapping_add(n);
        // Window in slots relative to the base: [lo, hi].
        let w_lo = off >> SLOT_BITS;
        let w_hi = (off.saturating_add(s << SLOT_BITS).saturating_sub(1)) >> SLOT_BITS;
        let mut lo = w_lo.max(t.last.saturating_add(gap)).max(earliest);
        if w_lo < earliest {
            stats.late_fills = stats.late_fills.wrapping_add(1);
        }
        let fwd = j.steps > 0;
        let new_dir: i8 = if fwd { 1 } else { -1 };
        let reversing = t.dir != new_dir;
        if reversing {
            // DIR changes at the frame boundary after the last old step
            // (DIR hold: that step's edge is at least one slot earlier),
            // and the first new step is at least one slot after the
            // boundary (DIR setup).
            if t.last != NEVER {
                let next_frame = t.last.div_euclid(s).saturating_add(1).saturating_mul(s);
                lo = lo.max(next_frame.saturating_add(1));
            }
        }
        // The window's last slot, or further when the clamps pushed `lo`
        // past it (a reversal waits for the next frame boundary): room for
        // every step at `gap` after `lo`.
        let hi = if lo > w_hi {
            lo.saturating_add(n.saturating_sub(1) as i32)
        } else {
            w_hi
        };
        if hi > limit {
            // A lagging player left too few frames: the window is cut
            // (counts stay exact; placement is compressed).
            stats.clamped = stats.clamped.wrapping_add(1);
        }
        let mut hi = hi.min(limit);
        let room = hi.saturating_sub(lo).saturating_add(1).max(0) as u32;
        // Precise at `gap`, else packed one slot apart, else a tail.
        // n <= 128 and gap <= S / 4: no overflow.
        let need_gap = n.saturating_sub(1).wrapping_mul(gap as u32).wrapping_add(1);
        let (step_gap, fits) = if need_gap <= room && level < self.levels() {
            (gap, n)
        } else if n <= room {
            stats.coarse = stats.coarse.wrapping_add(1);
            (1, n)
        } else {
            stats.coarse = stats.coarse.wrapping_add(1);
            (1, room)
        };
        let burst = level >= self.levels();
        // Coarser cells are aligned to frame starts, so motors and earlier
        // fills merge into the same slots.
        let cell_mask = if level == 0 {
            !0i32
        } else {
            !((1i32 << level.min(30)).wrapping_sub(1))
        };
        if level == 0
            && step_gap == gap
            && fits == n
            && !reversing
            && w_lo >= earliest
            && let Some(table) = table
        {
            // The common case (no merging, no clamp beyond spacing, no
            // reversal, not late), out of line with few live values.
            let cap = hi.wrapping_sub((n.wrapping_sub(1) as i32).wrapping_mul(gap));
            t.last = fast_fill(
                table,
                cross,
                off,
                lo.wrapping_sub(gap),
                cap,
                gap,
                s,
                self.base,
                b.step,
            );
            t.dir = new_dir;
            return;
        }
        let mut prev = NEVER;
        let mut i = 0u32;
        let mut first_frame = None;
        // Per step: an add (the crossing), compares, the frame tracked by
        // subtraction (no division), the word OR. Every value here is a
        // slot index below R * S or a Q.16 position below 2^24: wrapping
        // arithmetic cannot wrap.
        let mut cap = hi.wrapping_sub((fits.wrapping_sub(1) as i32).wrapping_mul(step_gap));
        let mut f = 0u32;
        let mut fstart = 0i32;
        for p in cross {
            if i >= fits {
                break;
            }
            let ideal = off.wrapping_add(p as i32) >> SLOT_BITS;
            let mut k = if burst {
                prev.wrapping_add(1).max(lo)
            } else {
                ideal.max(prev.wrapping_add(step_gap)).max(lo)
            };
            k = k.max(0);
            while k >= fstart.wrapping_add(s) {
                fstart = fstart.wrapping_add(s);
                f = f.wrapping_add(1);
            }
            if level > 0 && !burst {
                // Up to the next point of the coarser grid (aligned to
                // the frame start): never earlier than the ideal slot.
                let r = k.wrapping_sub(fstart);
                let up = r.wrapping_add(!cell_mask) & cell_mask;
                k = fstart.wrapping_add(up.min(s));
            }
            k = k.min(cap);
            cap = cap.wrapping_add(step_gap);
            if i == 0 && reversing && k == fstart {
                // DIR setup: never in a frame's first slot.
                k = k.wrapping_add(1);
                let rest = (fits.wrapping_sub(1) as i32).wrapping_mul(step_gap);
                hi = hi.max(k.wrapping_add(rest)).min(limit);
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
            if k <= prev || k > limit {
                // The clamps left no slot for this step (the DIR-setup
                // shift in a window filled to the last slot, a cut
                // window): it and the rest go to the tail, never onto
                // this motor's previous slot.
                break;
            }
            if k > ideal && ideal < earliest {
                stats.late_steps = stats.late_steps.wrapping_add(1);
            }
            let fr = self.base.wrapping_add(f);
            if first_frame.is_none() {
                first_frame = Some(fr);
            }
            put(fr, Place::Slot(k.wrapping_sub(fstart)), b.step);
            prev = k;
            i = i.wrapping_add(1);
        }
        // Whatever did not fit: burst tail of the last frame used.
        let tail = n.saturating_sub(i);
        if tail > 0 {
            stats.tail = stats.tail.wrapping_add(tail);
            let k = if prev == NEVER { hi } else { prev };
            let fr = self.base.wrapping_add(split(k, s).0);
            if first_frame.is_none() {
                first_frame = Some(fr);
            }
            // After the rounds this frame's tail already holds (an earlier
            // job of this fill, a catch-up sample, an earlier fill): a
            // round per step, never ORed onto one of this motor's.
            for _ in 0..tail {
                put(fr, Place::Tail(0, 0), b.step);
            }
            prev = prev.max(k);
        }
        if reversing && let Some(fr) = first_frame {
            dir(fr, b.dir_port, if fwd { b.dir_fwd } else { b.dir_rev });
        }
        t.dir = new_dir;
        t.last = prev;
    }

    /// Seal every frame that ends at or before `horizon` (device tick: no
    /// sample still to be evaluated can reach it; the motion context
    /// passes now + [`LEAD_TICKS`] motion ticks). A frame that already
    /// began (`now` past its start) first has its past steps moved to the
    /// first free future slots (late-fill rule; count exact). Returns the
    /// number of frames sealed.
    pub fn seal<const R: usize, const S: usize, const T: usize, const DP: usize>(
        &mut self,
        table: &Table<R, S, T, DP>,
        horizon: u32,
        now: u32,
    ) -> u32 {
        let mt = self.grid.motion_ticks();
        let mut n = 0u32;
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
                let cur = (into as u32)
                    .checked_div(self.grid.slot_ticks)
                    .unwrap_or(0)
                    .saturating_add(1);
                self.relocate_late(f, cur as usize);
            }
            f.start.store(self.base_tick, Ordering::Relaxed);
            f.ready.store(1, Ordering::Release);
            self.base = self.base.wrapping_add(1);
            self.base_tick = self.base_tick.wrapping_add(mt);
            let s = i32::from(self.grid.slots);
            for t in &mut self.tracks {
                if t.last != NEVER {
                    t.last = t.last.saturating_sub(s).max(NEVER);
                }
            }
            n = n.wrapping_add(1);
        }
        n
    }

    /// Move the steps in slots before `cur` to the first slots at or after
    /// it where that motor has no step (one slot apart), the rest to the
    /// tail.
    fn relocate_late<const S: usize, const T: usize, const DP: usize>(
        &mut self,
        f: &Frame<S, T, DP>,
        cur: usize,
    ) {
        let s = usize::from(self.grid.slots);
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
            if let Some(x) = f.set.get(k) {
                x.store(0, Ordering::Relaxed);
            }
            if let Some(m) = f.map.get(k / 32) {
                let v = m.load(Ordering::Relaxed);
                m.store(v & !(1 << (k % 32)), Ordering::Relaxed);
            }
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
            if add != 0 {
                f.put(k, add);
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
            t.last = NEVER;
            t.dir = 0;
        }
        self.stats.discarded = self.stats.discarded.wrapping_add(gone);
        gone
    }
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

    /// The frame is done: clear its flag and counters, move to the next.
    pub fn end<const R: usize, const S: usize, const T: usize, const DP: usize>(
        &mut self,
        table: &Table<R, S, T, DP>,
    ) {
        if let Some(f) = table.frame(self.frame) {
            f.tail_len.store(0, Ordering::Relaxed);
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
