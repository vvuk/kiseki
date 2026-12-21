// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Precise step output by DMA playback (`step-output "precise-dma"`): the motion
//! tick's side, without the hardware.
//!
//! One ring of [`RING`] BSRR words per GPIO port that carries a STEP or
//! DIR pin of a played motor. Slot `N` (counted from the arm instant, one
//! slot per pacing-timer period, 1 us on the H7) plays word `N mod RING` of
//! every ring at once. The motion tick takes each sample's
//! [`Entry`] (`step_interval::Filler::entry`, the interval mechanism's
//! placement) and renders its steps into the rings ([`Renderer::render`]):
//! step `i` at `first + i * interval`, its slot `(t - t_s) / slot`, the
//! STEP bit's set half in that slot's word and its reset half in the
//! next, subject to per-motor clamps (in slots):
//!
//! | rule | value |
//! |---|---|
//! | STEP high | exactly 1 slot |
//! | least period per motor | [`MIN_PERIOD`] = 2 slots |
//! | DIR change | at least 2 slots after the motor's last STEP set (1 after its fall); DIR on another ring than STEP: [`SKEW`] more |
//! | DIR setup | the next STEP set at least 1 slot after the DIR change; DIR on another ring than STEP: [`SKEW`] more |
//! | not in the past | every write at least [`AHEAD`] slots after the DMA's slot **at the store** (the device tick the board reads before each sample, not the tick's start) |
//! | horizon | every write before `now + RING - G - AHEAD` ([`Renderer::horizon`]); beyond it the steps are lost ([`RingStats::lost`], the board latches `StepRingOverflow`) |
//!
//! The rules hold per motor whatever ring a bit lands in: one pacing timer
//! clocks every ring, so slot numbers are one time line for all ports (a
//! DIR pin on one port and the STEP pin on another, the Sovol Zero's X).
//! A stream that lost pacing requests plays its words late; up to
//! [`SKEW`] slots the board's position check does not see it, and the
//! longer hold and setup across rings keep the DIR and STEP order.
//! A step moved by a clamp keeps its count ([`RingStats::moved`]); a step
//! placed after its window's end counts late ([`RingStats::late`]), never
//! dropped.
//!
//! Each tick the board first moves the renderer to the DMA's slot
//! ([`Renderer::advance`]) and clears the words played since the last tick
//! ([`Renderer::clear`]: only the dirty span, an idle tick costs a few
//! compares); then renders, each sample with the device tick read just
//! before it (the DMA has moved on while the tick evaluated and stored the
//! earlier samples: a step clamped to the earliest slot must be ahead of
//! the DMA when it is stored, not when the tick began). At a stop that drops steps (lock-out, a gate
//! trip with steps pending) [`Renderer::pending`] scans the unplayed words
//! for each motor's STEP set bit, the DIR words giving the sign: the exact
//! count of the steps not played.
//!
//! The rings are `[AtomicU32; RING]` (the DMA reads them; the tick only
//! loads and stores, Relaxed: a word the tick writes is at least
//! [`AHEAD`] slots ahead of the DMA, a word it clears at least [`AHEAD`]
//! behind). No allocation, no panic, no `unsafe`.
//!
//! [`RingCost`] and [`h7_dma`]: the fill's cost model and the advertised
//! per-tick limit (user decision 7, 2026-12-11: the pulse rule's 25 per
//! 50 us tick, kept while the model puts the tick at the limit within 3/4
//! of the period; amended 2026-12-12 by the reversal rule,
//! [`reversal_limit`]: a tick at the limit must also hold a reversal).

use crate::step_interval::Entry;
use core::sync::atomic::{AtomicU32, Ordering};

/// Words per ring (slots before a word is played again): 512, 2 KiB.
pub const RING: usize = 512;
const RMASK: u32 = (RING as u32).wrapping_sub(1);
const _: () = assert!(RING.is_power_of_two());
/// Most rings (GPIO ports with a STEP or DIR pin of a played motor) a
/// build takes: the pacing timer's update and four compare requests.
pub const MAX_RINGS: usize = 5;
/// Most motors a [`Renderer`] serves.
pub const MAX_MOTORS: usize = 8;
/// The dead-man gate in motion ticks (user decision 3, 2026-12-11): the
/// pacer stops when no motion tick retriggered it for this long.
pub const GATE_TICKS: u32 = 4;
/// Slots between the DMA's slot and the earliest word the tick writes,
/// and between the latest word it clears and the DMA's slot. The DMA's
/// slot for a write is read at the render ([`Renderer::render`]'s `now`):
/// the board's read of the device tick before the first store of a
/// sample must take less than one slot (`AHEAD - 1`), the floor of the
/// slot giving the other.
pub const AHEAD: u32 = 2;
/// Least period of one motor's steps, slots (STEP high 1, low at least 1).
pub const MIN_PERIOD: u32 = 2;
/// The most slots one ring's stream can fall behind the pacer and still
/// pass the board's position check ([`ring_offset`]: a ring is out of
/// step beyond [`AHEAD`] slots, and a ring in step reads up to one slot
/// past the expected one when a slot boundary falls between the device
/// tick read and the stream position read). A stream falls behind by
/// losing pacing requests (a request not served before the next merges
/// with it); it never runs ahead (one pacer clocks every ring). For a
/// motor whose DIR and STEP pins are on different rings the renderer
/// keeps its DIR hold and setup this many slots longer, so a skew the
/// check cannot see never reorders a DIR change and a STEP edge.
pub const SKEW: u32 = AHEAD + 1;

/// One ring's words.
pub type Ring = [AtomicU32; RING];

/// A zeroed ring (const: a `static`).
#[allow(clippy::declare_interior_mutable_const)]
pub const EMPTY_RING: Ring = [const { AtomicU32::new(0) }; RING];

/// Where one motor's STEP and DIR bits go: ring index and BSRR words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MotorPins {
    /// Ring (port) of the STEP pin.
    pub step_ring: u8,
    /// BSRR bit that drives STEP active (set half, or reset half when
    /// active low).
    pub step_on: u32,
    /// BSRR bit that drives STEP inactive.
    pub step_off: u32,
    /// Ring (port) of the DIR pin.
    pub dir_ring: u8,
    /// BSRR bit for the forward direction.
    pub dir_fwd: u32,
    /// BSRR bit for the reverse direction.
    pub dir_rev: u32,
}

impl MotorPins {
    /// From pin numbers (`0..16` within their port): STEP active high
    /// unless `step_low`; forward = DIR high unless `dir_invert`.
    pub const fn new(
        step_ring: u8,
        step_pin: u8,
        step_low: bool,
        dir_ring: u8,
        dir_pin: u8,
        dir_invert: bool,
    ) -> Self {
        let sp = (step_pin & 15) as u32;
        let dp = (dir_pin & 15) as u32;
        let (on, off) = (1u32 << sp, 1u32 << (sp + 16));
        let (hi, lo) = (1u32 << dp, 1u32 << (dp + 16));
        Self {
            step_ring,
            step_on: if step_low { off } else { on },
            step_off: if step_low { on } else { off },
            dir_ring,
            dir_fwd: if dir_invert { lo } else { hi },
            dir_rev: if dir_invert { hi } else { lo },
        }
    }
}

/// Per ring, the BSRR word that drives every STEP pin on its port
/// inactive (the OR of [`MotorPins::step_off`] of the motors whose STEP is
/// on that ring, mirror bits included when the map carries them). Every
/// stop path writes it to each ring's port once the streams have stopped:
/// a stop between a step's set word and its reset word leaves STEP active
/// otherwise, and the next step after the re-arm has no rising edge.
pub const fn step_off_words<const M: usize, const P: usize>(pins: &[MotorPins; M]) -> [u32; P] {
    let mut out = [0u32; P];
    let mut i = 0;
    while i < M {
        let r = pins[i].step_ring as usize;
        if r < P {
            out[r] |= pins[i].step_off;
        }
        i += 1;
    }
    out
}

/// A joined motor group's ring words ([`Renderer::render_group`]): per
/// ring the OR of its members' STEP words, and the DIR words written for
/// the group's two directions (the leader's forward: each member's
/// forward word, an inverted member's backward word).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GroupPins<const P: usize> {
    /// The members (bit per motor, the leader included).
    pub members: u8,
    /// The members inverted relative to the leader.
    pub invert: u8,
    /// Per ring, the members' STEP set words.
    pub step_on: [u32; P],
    /// Per ring, the members' STEP reset words.
    pub step_off: [u32; P],
    /// Per ring, the DIR words for the leader's forward direction.
    pub dir_fwd: [u32; P],
    /// Per ring, the DIR words for the leader's backward direction.
    pub dir_rev: [u32; P],
    /// [`SKEW`] when any member has its DIR pin on another ring than its
    /// STEP pin, else 0: the group's DIR hold and setup.
    pub skew: u32,
}

impl<const P: usize> GroupPins<P> {
    /// The words of the motors of `members` (bit per motor of `pins`)
    /// with those of `invert` inverted relative to the leader. `None`
    /// when a member's ring is not below `P`, or when one DIR word would
    /// set and reset the same pin (two members on one DIR pin, one
    /// inverted relative to the other: refused as `BadInvert`).
    #[allow(clippy::indexing_slicing)]
    pub const fn new<const M: usize>(
        pins: &[MotorPins; M],
        members: u8,
        invert: u8,
    ) -> Option<Self> {
        let mut g = Self {
            members,
            invert,
            step_on: [0; P],
            step_off: [0; P],
            dir_fwd: [0; P],
            dir_rev: [0; P],
            skew: 0,
        };
        let mut m = 0;
        while m < M && m < 8 {
            if members & (1 << m) != 0 {
                let p = pins[m];
                let (sr, dr) = (p.step_ring as usize, p.dir_ring as usize);
                if sr >= P || dr >= P {
                    return None;
                }
                g.step_on[sr] |= p.step_on;
                g.step_off[sr] |= p.step_off;
                let (f, r) = if invert & (1 << m) != 0 {
                    (p.dir_rev, p.dir_fwd)
                } else {
                    (p.dir_fwd, p.dir_rev)
                };
                g.dir_fwd[dr] |= f;
                g.dir_rev[dr] |= r;
                if sr != dr {
                    g.skew = SKEW;
                }
            }
            m += 1;
        }
        let mut r = 0;
        while r < P {
            if g.dir_fwd[r] & (g.dir_fwd[r] >> 16) != 0 || g.dir_rev[r] & (g.dir_rev[r] >> 16) != 0
            {
                return None;
            }
            r += 1;
        }
        Some(g)
    }
}

/// Zero every word of every ring: one loop, kept out of line (a cold path:
/// arm and stop; unrolled it costs kilobytes of flash in each caller).
#[inline(never)]
#[cold]
pub fn zero_rings<const P: usize>(rings: &[Ring; P]) {
    let mut i = 0usize;
    // The bound through `black_box`: a plain loop, not 512 unrolled stores.
    let n = core::hint::black_box(P * RING);
    while i < n {
        if let Some(w) = rings.get(i / RING).and_then(|r| r.get(i % RING)) {
            w.store(0, Ordering::Relaxed);
        }
        i += 1;
    }
}

/// Ring position check (the board's, each motion tick): `next` is ring
/// `k`'s stream position mod [`RING`] (`RING - NDTR`), `exp` the slot the
/// next word should be (`slot_of(now) + 1`, `now` read just before that
/// position). Returns the position on the renderer's slot line (taken
/// within half a ring of `exp`) and whether the ring is out of step: more
/// than [`AHEAD`] slots off. A ring in step reads between two slots
/// before `exp` (the arm instant up to two device ticks early, a stagger
/// compare not yet come) and one after (a slot boundary between the two
/// reads); a ring that has fallen more than [`SKEW`] slots behind is
/// always out of step.
pub fn ring_offset(next: u32, exp: u32) -> (u32, bool) {
    let half = RING as u32 / 2;
    let d = (next.wrapping_sub(exp).wrapping_add(half) & RMASK).wrapping_sub(half) as i32;
    (exp.wrapping_add(d as u32), d.unsigned_abs() > AHEAD)
}

/// The device tick at which slot 0 began, from the device tick `tick` and
/// the pacer's count `c5` read back to back just after the gate opened
/// (the pacer started at `arr`, so its first clock overflows into slot 0),
/// `clocks_per_tick` pacer clocks per device tick. One device tick is
/// taken off so the error is one-sided: `t_s` up to two device ticks
/// early, never late (the renderer then places its earliest word later,
/// the safe side). A pacer that has not counted yet (`c5` in the upper
/// half: still at `arr`) is slot 0 about to begin.
pub fn arm_tick(tick: u32, c5: u32, arr: u32, clocks_per_tick: u32) -> u32 {
    let c = if c5 > arr / 2 { 0 } else { c5 };
    tick.wrapping_sub(c.checked_div(clocks_per_tick).unwrap_or(0))
        .wrapping_sub(1)
}

/// The renderer's statistics (device-local; counters wrap).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RingStats {
    /// Entries rendered (motor samples with steps).
    pub entries: u32,
    /// Steps placed.
    pub steps: u32,
    /// Steps a clamp moved off their ideal slot (count kept).
    pub moved: u32,
    /// Steps placed after their window's end (count kept).
    pub late: u32,
    /// DIR changes written.
    pub dir_changes: u32,
    /// Steps beyond the horizon, not placed: the board latches
    /// `StepRingOverflow` (the pins would no longer carry the count).
    pub lost: u32,
    /// Furthest write ahead of the DMA's slot (high-water, slots).
    pub ahead_max: u32,
    /// Words cleared after play.
    pub cleared: u32,
    /// Steps dropped unplayed by [`Renderer::drop_all`] (a lock-out).
    pub dropped: u32,
}

/// Per motor: the last STEP set placed and the DIR level placed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Track {
    /// Slot of the last STEP set (valid with `has_last`).
    last: u32,
    has_last: bool,
    /// Direction of the DIR level placed last (0: none since arming).
    dir: i8,
}

/// `a` after `b` on the wrapping slot line.
#[inline(always)]
const fn after(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) > 0
}

#[inline(always)]
const fn later(a: u32, b: u32) -> u32 {
    if after(a, b) { a } else { b }
}

#[inline(always)]
fn word<const P: usize>(rings: &[Ring; P], r: u8, slot: u32) -> Option<&AtomicU32> {
    rings.get(usize::from(r))?.get((slot & RMASK) as usize)
}

#[inline(always)]
fn or_word<const P: usize>(rings: &[Ring; P], r: u8, slot: u32, bits: u32) {
    if let Some(w) = word(rings, r, slot) {
        w.store(w.load(Ordering::Relaxed) | bits, Ordering::Relaxed);
    }
}

/// One entry's steps for [`place_steps`]: what the per-step loop reads,
/// and the motor's last step and the ring's frontier it carries on.
#[derive(Clone, Copy)]
struct Steps {
    base: u32,
    earliest: u32,
    horizon: u32,
    end: u32,
    step_q: u32,
    n: u32,
    on: u32,
    off: u32,
    last: u32,
    has_last: bool,
    /// The STEP ring's frontier (one past the last slot written).
    frontier: u32,
    ahead_max: u32,
}

/// An entry's slots on the renderer's line ([`Renderer::render`]).
#[derive(Clone, Copy)]
struct Times {
    /// No write before it: [`AHEAD`] after the DMA's slot at the store.
    earliest: u32,
    horizon: u32,
    /// The slot of the window's end (a step after it is late).
    end: u32,
    /// Q.16 slots between steps.
    step_q: u32,
    /// The first step's time, Q.16 slots from the present.
    q0: i32,
}

/// What [`place_steps`] counted.
#[derive(Clone, Copy)]
struct Placed {
    placed: u32,
    moved: u32,
    late: u32,
}

/// [`place_fast`]'s bounds: every slot it compares within this many slots
/// of the present.
const FAST_SPAN: i32 = 1 << 20;
/// Which loop [`Renderer::render`] took and why not the fast one, counted
/// per thread (tests only: the golden test checks that every path ran).
#[cfg(test)]
pub(crate) mod paths {
    use core::cell::Cell;
    // No "horizon far": the horizon is a fixed distance from the ring
    // boundary at the present, whatever the entry.
    pub const N: usize = 9;
    pub const NAMES: [&str; N] = [
        "fast loop",
        "general loop",
        "motor's last step far",
        "n over the fast limit",
        "last time over i32",
        "window end far",
        "frontier far",
        "earliest slot far",
        "STEP words not mirrored",
    ];
    std::thread_local!(static COUNTS: Cell<[u32; N]> = const { Cell::new([0; N]) });
    pub fn note(hit: [bool; N]) {
        COUNTS.with(|c| {
            let mut a = c.get();
            for (x, h) in a.iter_mut().zip(hit) {
                *x += u32::from(h);
            }
            c.set(a);
        });
    }
    /// The counts since the last call.
    pub fn take() -> [u32; N] {
        COUNTS.with(|c| c.replace([0; N]))
    }
}

/// [`place_fast`]'s most steps (three 10-bit counts share a word).
const FAST_STEPS: u32 = (1 << 10) - 1;

/// [`place_steps`] for the usual entry, in slot numbers counted from the
/// ring boundary at or before the present (`base & !RMASK`): signed, the
/// ring index the slot itself, so the loop needs no `base`. Its arguments
/// are in those numbers (`floor`, `horizon`, `end`; `acc` the steps' Q.16
/// times plus the present's offset from that boundary). [`Renderer::render`]
/// takes it when every
/// slot the loop compares is within [`FAST_SPAN`] of the present (the
/// earliest slot and the horizon at or after it, the window's end, the
/// motor's last step, the ring's frontier), every time it reads
/// (`q0 + i * step_q`, `i < n`) fits an `i32`, `n <= FAST_STEPS`, and the
/// STEP reset word is the set word with its halves swapped (every real
/// map: a STEP pin and its mirror). Then no difference of two slots
/// reaches 2^31, so on the wrapping slot line `after` is `>` and `later`
/// is the larger: `floor` is `later(earliest, last + MIN_PERIOD)` (or the
/// earliest slot alone), a step at `max(ideal, floor)`, the next floor 2
/// slots on. Every step placed is later than the one before and not
/// before the present (`floor >= earliest > base`), so the ring's
/// frontier, the motor's last step and the furthest write ahead
/// ([`RingStats::ahead_max`]) are the last step's: [`Renderer::render`]
/// takes them from it, as the general loop's per-step updates give them.
/// Left (bits 0..10), moved (10..20) and late (20..30) in one word, the
/// reset half by rotation: per step the four ring accesses (two
/// read-modify-writes) and two reloads of stack arguments, nothing else
/// in memory.
/// Returns that word and the slot of the last step placed.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn place_fast(
    ring: &Ring,
    floor: i32,
    horizon: i32,
    end: i32,
    step_q: u32,
    acc: i32,
    on: u32,
    n: u32,
) -> (u32, i32) {
    let mut c = n;
    let mut acc = acc;
    let mut floor = floor;
    while c & FAST_STEPS != 0 {
        let ideal = acc >> 16;
        // The value after the last step may wrap; it is never read.
        acc = acc.wrapping_add(step_q as i32);
        let s = if ideal > floor { ideal } else { floor };
        let s1 = s.wrapping_add(1);
        if s1 >= horizon {
            break;
        }
        if let Some(w) = ring.get((s as u32 & RMASK) as usize) {
            w.store(w.load(Ordering::Relaxed) | on, Ordering::Relaxed);
        }
        if let Some(w) = ring.get((s1 as u32 & RMASK) as usize) {
            w.store(
                w.load(Ordering::Relaxed) | on.rotate_left(16),
                Ordering::Relaxed,
            );
        }
        c = c
            .wrapping_sub(1)
            .wrapping_add(u32::from(s != ideal) << 10)
            .wrapping_add(u32::from(s > end) << 20);
        floor = s.wrapping_add(MIN_PERIOD as i32);
    }
    (c, floor.wrapping_sub(MIN_PERIOD as i32))
}

/// The per-step loop of [`Renderer::render`] (module doc table): step `i`
/// at its ideal slot, clamped to the earliest slot and the least period,
/// set word in `s` and reset word in `s + 1`, until the horizon. Kept out
/// of line with every value in a local: inlined into the motion tick's
/// large function its loop invariants and statistics lived on the stack
/// and in `self`, one uncached load or store each per step on the H7
/// (K-660); here the four ring accesses are meant to be the loop's
/// only memory accesses (its disassembly was not counted). The statistics, the motor's last step and the frontier are
/// folded in registers in the same order as one step at a time, so the
/// result is the same on every input.
#[inline(never)]
fn place_steps(ring: &Ring, k: &mut Steps, q0: i32) -> Placed {
    let Steps {
        base,
        earliest,
        horizon,
        end,
        step_q,
        n,
        on,
        off,
        mut last,
        mut has_last,
        mut frontier,
        mut ahead_max,
    } = *k;
    // Steps left, and the moved (low half) and late (high half) counts
    // in one word: each is at most `n <= 2^15`.
    let mut acc = i64::from(q0);
    let mut left = n;
    let mut counts = 0u32;
    while left != 0 {
        let ideal = base.wrapping_add((acc >> 16) as i32 as u32);
        // Never saturates (|q0| < 2^31, at most 2^15 steps of under 2^32):
        // kept as the arithmetic the digest pins.
        acc = acc.saturating_add(i64::from(step_q));
        let mut s = later(ideal, earliest);
        if has_last {
            s = later(s, last.wrapping_add(MIN_PERIOD));
        }
        // Set in `s`, reset in `s + 1`: both before the horizon.
        let s1 = s.wrapping_add(1);
        if !after(horizon, s1) {
            break;
        }
        if let Some(w) = ring.get((s & RMASK) as usize) {
            w.store(w.load(Ordering::Relaxed) | on, Ordering::Relaxed);
        }
        if let Some(w) = ring.get((s1 & RMASK) as usize) {
            w.store(w.load(Ordering::Relaxed) | off, Ordering::Relaxed);
        }
        let next = s1.wrapping_add(1);
        if after(next, frontier) {
            frontier = next;
        }
        counts = counts
            .wrapping_add(u32::from(s != ideal))
            .wrapping_add(u32::from(after(s, end)) << 16);
        let ahead = s1.wrapping_sub(base);
        if ahead > ahead_max {
            ahead_max = ahead;
        }
        last = s;
        has_last = true;
        left = left.wrapping_sub(1);
    }
    k.last = last;
    k.has_last = has_last;
    k.frontier = frontier;
    k.ahead_max = ahead_max;
    Placed {
        placed: n.wrapping_sub(left),
        moved: counts & 0xFFFF,
        late: counts >> 16,
    }
}

/// The motion tick's side of the DMA playback: `M` motors into `P` rings,
/// `ST` device ticks per slot (a constant: the slot arithmetic divides by
/// it, and a division by a constant is a multiply with no panic path).
#[derive(Clone, Copy, Debug)]
pub struct Renderer<const M: usize, const P: usize, const ST: u32> {
    pins: [MotorPins; M],
    /// Slots per motion tick.
    tick_slots: u32,
    /// The DMA's slot at the last [`Renderer::advance`], and its start
    /// tick (`t_s + base_slot * slot_ticks`).
    base_slot: u32,
    base_tick: u32,
    tracks: [Track; M],
    /// Per ring: every word before this slot is zero (as far as this
    /// renderer wrote it).
    cleared: [u32; P],
    /// Per ring: one past the last slot written.
    frontier: [u32; P],
    /// Statistics.
    pub stats: RingStats,
}

impl<const M: usize, const P: usize, const ST: u32> Renderer<M, P, ST> {
    /// For `pins`, `ST` device ticks per slot (H7: 8 at 8 MHz) and a
    /// motion tick of `tick_slots` slots (H7: 50). `None`: a ring index
    /// `>= P`, more than [`MAX_MOTORS`] / [`MAX_RINGS`], a zero slot, or a
    /// motion tick so long that the gate and the placing lead do not fit
    /// the ring (`tick_slots * (GATE_TICKS + 3) + 2 * AHEAD > RING`), or
    /// `ST` above `i32::MAX` (the slot arithmetic is signed).
    pub fn new(pins: [MotorPins; M], tick_slots: u32) -> Option<Self> {
        if M > MAX_MOTORS
            || P > MAX_RINGS
            || P == 0
            || ST == 0
            || ST > i32::MAX as u32
            || tick_slots == 0
        {
            return None;
        }
        let need = tick_slots
            .checked_mul(GATE_TICKS.checked_add(3)?)?
            .checked_add(2 * AHEAD)?;
        if need > RING as u32 {
            return None;
        }
        if pins
            .iter()
            .any(|p| usize::from(p.step_ring) >= P || usize::from(p.dir_ring) >= P)
        {
            return None;
        }
        Some(Self {
            pins,
            tick_slots,
            base_slot: 0,
            base_tick: 0,
            tracks: [Track::default(); M],
            cleared: [0; P],
            frontier: [0; P],
            stats: RingStats::default(),
        })
    }

    /// The pin map.
    pub fn pins(&self) -> &[MotorPins; M] {
        &self.pins
    }

    /// Device ticks per slot.
    pub fn slot_ticks(&self) -> u32 {
        ST
    }

    /// The gate time in slots.
    pub fn gate_slots(&self) -> u32 {
        self.tick_slots.saturating_mul(GATE_TICKS)
    }

    /// Playback (re)starts: slot 0 begins at device tick `t_s`. Zeroes
    /// every ring and forgets every motor's last step and DIR level (the
    /// first step of each motor writes its DIR again).
    pub fn arm(&mut self, rings: &[Ring; P], t_s: u32) {
        zero_rings(rings);
        self.rebase(t_s);
    }

    /// [`Renderer::arm`] without the zeroing: the rings are already zero
    /// (the board zeroes them before it starts the streams, then learns
    /// `t_s`).
    pub fn rebase(&mut self, t_s: u32) {
        self.base_slot = 0;
        self.base_tick = t_s;
        self.tracks = [Track::default(); M];
        self.cleared = [0; P];
        self.frontier = [0; P];
    }

    /// The DMA's slot at device tick `now` (the slot playing then), kept as
    /// the renderer's present. `now` before the present keeps it.
    pub fn advance(&mut self, now: u32) -> u32 {
        let d = now.wrapping_sub(self.base_tick) as i32;
        if d > 0 {
            let q = (d as u32).checked_div(ST).unwrap_or(0);
            self.base_slot = self.base_slot.wrapping_add(q);
            self.base_tick = self.base_tick.wrapping_add(q.wrapping_mul(ST));
        }
        self.base_slot
    }

    /// The renderer's present ([`Renderer::advance`]).
    pub fn now_slot(&self) -> u32 {
        self.base_slot
    }

    /// The slot holding device tick `t` (floor), on the present's line.
    pub fn slot_of(&self, t: u32) -> u32 {
        let d = t.wrapping_sub(self.base_tick) as i32;
        self.base_slot
            .wrapping_add(d.checked_div_euclid(ST as i32).unwrap_or(0) as u32)
    }

    /// The device tick slot `s` starts at.
    pub fn tick_of(&self, s: u32) -> u32 {
        self.base_tick
            .wrapping_add(s.wrapping_sub(self.base_slot).wrapping_mul(ST))
    }

    /// First slot no write may reach: `now + RING - G - AHEAD`.
    pub fn horizon(&self) -> u32 {
        self.base_slot
            .wrapping_add(RING as u32)
            .wrapping_sub(self.gate_slots())
            .wrapping_sub(AHEAD)
    }

    /// One past the last slot written, over every ring.
    pub fn frontier(&self) -> u32 {
        let mut f = self.base_slot;
        for x in self.frontier {
            f = later(x, f);
        }
        f
    }

    /// Zero the words played since the last call: per ring the dirty span
    /// up to `now - AHEAD`. Returns the words written.
    pub fn clear(&mut self, rings: &[Ring; P]) -> u32 {
        let upto = self.base_slot.wrapping_sub(AHEAD);
        let mut n = 0u32;
        for (r, (c, f)) in self
            .cleared
            .iter_mut()
            .zip(self.frontier.iter_mut())
            .enumerate()
        {
            let end = if after(*f, upto) { upto } else { *f };
            let mut s = *c;
            let mut k = 0;
            while after(end, s) && k < RING {
                if let Some(w) = rings.get(r).and_then(|g| g.get((s & RMASK) as usize)) {
                    w.store(0, Ordering::Relaxed);
                }
                s = s.wrapping_add(1);
                n = n.wrapping_add(1);
                k = k.wrapping_add(1);
            }
            *c = later(upto, *c);
            // Nothing left to clear: keep the span next to the present.
            if !after(*f, *c) {
                *f = *c;
            }
        }
        // A motor idle for a ring's length: its last step is history (the
        // slot line wraps after 2^31 slots). This runs at every motion
        // tick, idle ones too (the board calls `advance` then `clear`
        // before it renders, `DmaOut::begin`), and it is what keeps every
        // remembered slot near the present: an idle long enough to wrap
        // the slot line would otherwise leave a stale one looking ahead,
        // and the next move's steps clamped past the horizon and lost
        // (K-808 audit; the same shape as K-802 and K-808 in the other
        // two outputs). Each ring's cleared span and frontier are moved
        // to the present just above for the same reason.
        let old = self.base_slot.wrapping_sub(RING as u32);
        for t in &mut self.tracks {
            if t.has_last && !after(t.last, old) {
                t.has_last = false;
            }
        }
        self.stats.cleared = self.stats.cleared.wrapping_add(n);
        n
    }

    /// Render one sample's steps (`e`, from `step_interval::Filler::entry`)
    /// for `motor` ([`Renderer::advance`] first, at the tick's start; the
    /// played words cleared by [`Renderer::clear`]). `now` is the device
    /// tick read just before this call: no word goes before
    /// `slot_of(now) + AHEAD` (the DMA has played on since the tick's
    /// start; a `now` before the present counts as the present). Returns
    /// the steps placed; the rest (beyond the horizon) are counted in
    /// [`RingStats::lost`].
    pub fn render(&mut self, rings: &[Ring; P], motor: usize, e: &Entry, now: u32) -> u32 {
        let n = u32::from(e.steps.unsigned_abs());
        if n == 0 {
            return 0;
        }
        let (Some(pins), Some(tr)) = (
            self.pins.get(motor).copied(),
            self.tracks.get(motor).copied(),
        ) else {
            self.stats.lost = self.stats.lost.wrapping_add(n);
            return 0;
        };
        let mut tr = tr;
        self.stats.entries = self.stats.entries.wrapping_add(1);
        let base = self.base_slot;
        let Times {
            earliest,
            horizon,
            end,
            step_q,
            q0,
        } = self.times(e, now, n);
        let dir: i8 = if e.steps > 0 { 1 } else { -1 };
        // DIR and STEP on different rings: the hold and setup [`SKEW`]
        // slots longer (a stream behind by up to that much keeps the order).
        let skew = if pins.dir_ring != pins.step_ring {
            SKEW
        } else {
            0
        };
        // DIR first when it changes: as early as the hold allows.
        if tr.dir != dir {
            let mut d = earliest;
            if tr.has_last {
                d = later(tr.last.wrapping_add(MIN_PERIOD).wrapping_add(skew), d);
            }
            if !after(horizon, d) {
                self.stats.lost = self.stats.lost.wrapping_add(n);
                return 0;
            }
            let bits = if dir > 0 { pins.dir_fwd } else { pins.dir_rev };
            or_word(rings, pins.dir_ring, d, bits);
            self.mark(pins.dir_ring, d);
            self.stats.dir_changes = self.stats.dir_changes.wrapping_add(1);
            tr.dir = dir;
            // The setup: the next STEP set at least one slot (plus the
            // skew across rings) after it.
            tr.last = d
                .wrapping_sub(MIN_PERIOD)
                .wrapping_add(1)
                .wrapping_add(skew);
            tr.has_last = true;
        }
        let sr = usize::from(pins.step_ring);
        // `new` refuses a STEP ring `>= P`: both are always there.
        let (Some(ring), Some(&frontier)) = (rings.get(sr), self.frontier.get(sr)) else {
            self.stats.lost = self.stats.lost.wrapping_add(n);
            return 0;
        };
        // The last time the loop reads, `q0 + (n - 1) * step_q` (< 2^47).
        let top = i64::from(q0)
            .wrapping_add(i64::from(n.wrapping_sub(1)).wrapping_mul(i64::from(step_q)));
        let rel = |x: u32| x.wrapping_sub(base) as i32;
        let near = |v: i32| (-FAST_SPAN..=FAST_SPAN).contains(&v);
        let (e_r, h_r, end_r, f_r) = (rel(earliest), rel(horizon), rel(end), rel(frontier));
        let floor = if tr.has_last {
            let l = rel(tr.last);
            near(l).then(|| e_r.max(l.wrapping_add(MIN_PERIOD as i32)))
        } else {
            Some(e_r)
        };
        // The present's offset from the ring boundary before it: the fast
        // loop's slots are counted from that boundary.
        let b0 = (base & RMASK) as i32;
        let fast = n <= FAST_STEPS
            && top.wrapping_add(i64::from(b0) << 16) <= i64::from(i32::MAX)
            && (0..=FAST_SPAN).contains(&e_r)
            && (0..=FAST_SPAN).contains(&h_r)
            && near(end_r)
            && near(f_r)
            && pins.step_off == pins.step_on.rotate_left(16);
        #[cfg(test)]
        paths::note([
            fast && floor.is_some(),
            !fast || floor.is_none(),
            floor.is_none(),
            n > FAST_STEPS,
            top.wrapping_add(i64::from(b0) << 16) > i64::from(i32::MAX),
            !near(end_r),
            !near(f_r),
            !(0..=FAST_SPAN).contains(&e_r),
            pins.step_off != pins.step_on.rotate_left(16),
        ]);
        let Some(floor) = floor.filter(|_| fast) else {
            if let Some(t) = self.tracks.get_mut(motor) {
                *t = tr;
            }
            return self.render_general(rings, motor, e, now, n);
        };
        // Every value below within 2^21 of zero: the sums are exact.
        let (c, last) = place_fast(
            ring,
            floor.wrapping_add(b0),
            h_r.wrapping_add(b0),
            end_r.wrapping_add(b0),
            step_q,
            q0.wrapping_add(b0 << 16),
            pins.step_on,
            n,
        );
        let last = last.wrapping_sub(b0);
        let placed = n.wrapping_sub(c & FAST_STEPS);
        if placed != 0 {
            tr.last = base.wrapping_add(last as u32);
            tr.has_last = true;
            let next = last.wrapping_add(MIN_PERIOD as i32);
            if next > f_r
                && let Some(f) = self.frontier.get_mut(sr)
            {
                *f = base.wrapping_add(next as u32);
            }
            // At least 1: every step is at or after the earliest slot,
            // itself after the present.
            let ahead = last.wrapping_add(1) as u32;
            if ahead > self.stats.ahead_max {
                self.stats.ahead_max = ahead;
            }
        }
        let (moved, late) = ((c >> 10) & FAST_STEPS, (c >> 20) & FAST_STEPS);
        if let Some(t) = self.tracks.get_mut(motor) {
            *t = tr;
        }
        self.count(n, placed, moved, late)
    }

    /// The statistics of one entry of `n` steps; returns `placed`.
    #[inline(always)]
    fn count(&mut self, n: u32, placed: u32, moved: u32, late: u32) -> u32 {
        self.stats.moved = self.stats.moved.wrapping_add(moved);
        self.stats.late = self.stats.late.wrapping_add(late);
        self.stats.steps = self.stats.steps.wrapping_add(placed);
        self.stats.lost = self.stats.lost.wrapping_add(n.wrapping_sub(placed));
        placed
    }

    /// An entry's slots ([`Renderer::render`]).
    #[inline(always)]
    fn times(&self, e: &Entry, now: u32, n: u32) -> Times {
        // The first step's time in Q.16 slots from the present (the entry
        // is at most a few motion ticks away: clamp the offset so the
        // shift cannot overflow; a far entry then lands on a clamp).
        let off = (e.first.wrapping_sub(self.base_tick) as i32).clamp(-(1 << 14), 1 << 14);
        Times {
            // The DMA's slot at the store: the clamp to the earliest slot
            // is taken from it, never from the tick's start.
            earliest: later(self.slot_of(now), self.base_slot).wrapping_add(AHEAD),
            horizon: self.horizon(),
            end: self.slot_of(e.end),
            step_q: if n > 1 {
                e.interval.checked_div(ST).unwrap_or(0)
            } else {
                0
            },
            q0: ((off << 16) | i32::from(e.frac))
                .checked_div_euclid(ST as i32)
                .unwrap_or(0),
        }
    }

    /// [`Renderer::render`]'s steps through [`place_steps`], the DIR
    /// already written (an entry [`place_fast`] does not take: none on a
    /// real map within the per-tick limit). Out of line and cold: its
    /// setup is not in the motion tick's code.
    #[cold]
    #[inline(never)]
    fn render_general(
        &mut self,
        rings: &[Ring; P],
        motor: usize,
        e: &Entry,
        now: u32,
        n: u32,
    ) -> u32 {
        let t = self.times(e, now, n);
        let (Some(pins), Some(mut tr)) = (
            self.pins.get(motor).copied(),
            self.tracks.get(motor).copied(),
        ) else {
            return self.count(n, 0, 0, 0);
        };
        let sr = usize::from(pins.step_ring);
        let (Some(ring), Some(&frontier)) = (rings.get(sr), self.frontier.get(sr)) else {
            return self.count(n, 0, 0, 0);
        };
        let mut k = Steps {
            base: self.base_slot,
            earliest: t.earliest,
            horizon: t.horizon,
            end: t.end,
            step_q: t.step_q,
            n,
            on: pins.step_on,
            off: pins.step_off,
            last: tr.last,
            has_last: tr.has_last,
            frontier,
            ahead_max: self.stats.ahead_max,
        };
        let p = place_steps(ring, &mut k, t.q0);
        tr.last = k.last;
        tr.has_last = k.has_last;
        if let Some(f) = self.frontier.get_mut(sr) {
            *f = k.frontier;
        }
        if let Some(t) = self.tracks.get_mut(motor) {
            *t = tr;
        }
        self.stats.ahead_max = k.ahead_max;
        self.count(n, p.placed, p.moved, p.late)
    }

    /// Render one sample of a joined motor group (`crate::dma_group`):
    /// the sample's entry `e` is the leader's, placed once on the group's
    /// line and written into every member's ring words (`g`). The group's
    /// track is taken from its members' tracks: the latest last step of
    /// any member (so every member keeps its least period and DIR hold),
    /// and a DIR change when any member's DIR level differs from the one
    /// the sample needs (the leader's direction, the opposite for an
    /// inverted member). A DIR change writes every member's DIR word in
    /// one slot, with the hold and setup widened by [`SKEW`] when any
    /// member has DIR on another ring than STEP ([`GroupPins::skew`]).
    /// The steps are placed with the same clamps as [`Renderer::render`],
    /// once per ring that carries a member's STEP pin: the placement
    /// depends only on the entry, the present, the horizon and the
    /// group's last step, so every ring gets the same slots (a member on
    /// the leader's ring rides in the same words). Afterwards every
    /// member's track holds the group's last step and its own direction,
    /// so a split needs no hand-over and [`Renderer::pending`] counts each
    /// member's unplayed steps from its own pins. Returns the steps placed
    /// (per schedule); the rest count in [`RingStats::lost`] once.
    pub fn render_group(
        &mut self,
        rings: &[Ring; P],
        g: &GroupPins<P>,
        e: &Entry,
        now: u32,
    ) -> u32 {
        let n = u32::from(e.steps.unsigned_abs());
        if n == 0 {
            return 0;
        }
        self.stats.entries = self.stats.entries.wrapping_add(1);
        let base = self.base_slot;
        let t = self.times(e, now, n);
        let dir: i8 = if e.steps > 0 { 1 } else { -1 };
        let want = |m: usize| {
            if g.invert & (1u8 << (m & 7)) != 0 {
                -dir
            } else {
                dir
            }
        };
        let mut last = 0u32;
        let mut has_last = false;
        let mut change = false;
        for (m, tr) in self.tracks.iter().enumerate().take(8) {
            if g.members & (1u8 << m) == 0 {
                continue;
            }
            change |= tr.dir != want(m);
            if tr.has_last {
                last = if has_last {
                    later(last, tr.last)
                } else {
                    tr.last
                };
                has_last = true;
            }
        }
        if change {
            let mut d = t.earliest;
            if has_last {
                d = later(last.wrapping_add(MIN_PERIOD).wrapping_add(g.skew), d);
            }
            if !after(t.horizon, d) {
                self.stats.lost = self.stats.lost.wrapping_add(n);
                return 0;
            }
            for r in 0..P {
                let bits = if dir > 0 {
                    g.dir_fwd.get(r)
                } else {
                    g.dir_rev.get(r)
                }
                .copied()
                .unwrap_or(0);
                if bits != 0 {
                    or_word(rings, r as u8, d, bits);
                    self.mark(r as u8, d);
                }
            }
            self.stats.dir_changes = self.stats.dir_changes.wrapping_add(1);
            last = d
                .wrapping_sub(MIN_PERIOD)
                .wrapping_add(1)
                .wrapping_add(g.skew);
            has_last = true;
        }
        let top = i64::from(t.q0)
            .wrapping_add(i64::from(n.wrapping_sub(1)).wrapping_mul(i64::from(t.step_q)));
        let rel = |x: u32| x.wrapping_sub(base) as i32;
        let near = |v: i32| (-FAST_SPAN..=FAST_SPAN).contains(&v);
        let (e_r, h_r, end_r) = (rel(t.earliest), rel(t.horizon), rel(t.end));
        let floor = if has_last {
            let l = rel(last);
            near(l).then(|| e_r.max(l.wrapping_add(MIN_PERIOD as i32)))
        } else {
            Some(e_r)
        };
        let b0 = (base & RMASK) as i32;
        let mut fast = n <= FAST_STEPS
            && top.wrapping_add(i64::from(b0) << 16) <= i64::from(i32::MAX)
            && (0..=FAST_SPAN).contains(&e_r)
            && (0..=FAST_SPAN).contains(&h_r)
            && near(end_r);
        for r in 0..P {
            let (Some(&on), Some(&off), Some(&f)) =
                (g.step_on.get(r), g.step_off.get(r), self.frontier.get(r))
            else {
                continue;
            };
            if on != 0 {
                fast &= near(rel(f)) && off == on.rotate_left(16);
            }
        }
        let floor = floor.filter(|_| fast);
        // The first ring's result (every ring places the same slots).
        let mut res: Option<(Placed, u32, bool)> = None;
        for r in 0..P {
            let (Some(ring), Some(&on), Some(&off), Some(&f)) = (
                rings.get(r),
                g.step_on.get(r),
                g.step_off.get(r),
                self.frontier.get(r),
            ) else {
                continue;
            };
            if on == 0 {
                continue;
            }
            let out = if let Some(floor) = floor {
                let (c, l) = place_fast(
                    ring,
                    floor.wrapping_add(b0),
                    h_r.wrapping_add(b0),
                    end_r.wrapping_add(b0),
                    t.step_q,
                    t.q0.wrapping_add(b0 << 16),
                    on,
                    n,
                );
                let l = l.wrapping_sub(b0);
                let placed = n.wrapping_sub(c & FAST_STEPS);
                let (mut nl, mut nh) = (last, has_last);
                if placed != 0 {
                    nl = base.wrapping_add(l as u32);
                    nh = true;
                    let next = l.wrapping_add(MIN_PERIOD as i32);
                    if next > rel(f)
                        && let Some(fr) = self.frontier.get_mut(r)
                    {
                        *fr = base.wrapping_add(next as u32);
                    }
                    let ahead = l.wrapping_add(1) as u32;
                    if ahead > self.stats.ahead_max {
                        self.stats.ahead_max = ahead;
                    }
                }
                let p = Placed {
                    placed,
                    moved: (c >> 10) & FAST_STEPS,
                    late: (c >> 20) & FAST_STEPS,
                };
                (p, nl, nh)
            } else {
                let mut k = Steps {
                    base,
                    earliest: t.earliest,
                    horizon: t.horizon,
                    end: t.end,
                    step_q: t.step_q,
                    n,
                    on,
                    off,
                    last,
                    has_last,
                    frontier: f,
                    ahead_max: self.stats.ahead_max,
                };
                let p = place_steps(ring, &mut k, t.q0);
                if let Some(fr) = self.frontier.get_mut(r) {
                    *fr = k.frontier;
                }
                self.stats.ahead_max = k.ahead_max;
                (p, k.last, k.has_last)
            };
            if res.is_none() {
                res = Some(out);
            }
        }
        let (p, nl, nh) = res.unwrap_or((
            Placed {
                placed: 0,
                moved: 0,
                late: 0,
            },
            last,
            has_last,
        ));
        for (m, tr) in self.tracks.iter_mut().enumerate().take(8) {
            if g.members & (1u8 << m) != 0 {
                *tr = Track {
                    last: nl,
                    has_last: nh,
                    dir: want(m),
                };
            }
        }
        self.count(n, p.placed, p.moved, p.late)
    }

    #[inline(always)]
    fn mark(&mut self, r: u8, s: u32) {
        if let Some(f) = self.frontier.get_mut(usize::from(r)) {
            let next = s.wrapping_add(1);
            if after(next, *f) {
                *f = next;
            }
        }
    }

    /// Steps placed but not played, per motor with their sign, when ring
    /// `r` has played every slot before `pos[r]` (the DMA positions at a
    /// stop): the STEP set bits from each ring's position to the frontier,
    /// the direction from the DIR words after them. Exact as long as the
    /// positions are within a ring's length behind the frontier.
    pub fn pending(&self, rings: &[Ring; P], pos: &[u32; P]) -> [i32; M] {
        let mut out = [0i32; M];
        let top = self.frontier();
        let mut low = top;
        for p in pos {
            if after(low, *p) {
                low = *p;
            }
        }
        // At most one ring's length (older words are overwritten).
        if top.wrapping_sub(low) > RING as u32 {
            low = top.wrapping_sub(RING as u32);
        }
        let mut cur: [i8; M] = [0; M];
        for (c, t) in cur.iter_mut().zip(self.tracks.iter()) {
            *c = t.dir;
        }
        let mut s = top;
        while after(s, low) {
            s = s.wrapping_sub(1);
            for (m, p) in self.pins.iter().enumerate() {
                let played = pos
                    .get(usize::from(p.step_ring))
                    .is_none_or(|q| after(*q, s));
                if !played
                    && let Some(w) = word(rings, p.step_ring, s)
                    && w.load(Ordering::Relaxed) & p.step_on != 0
                    && let (Some(o), Some(c)) = (out.get_mut(m), cur.get(m))
                {
                    *o = o.wrapping_add(i32::from(*c));
                }
                // A DIR word: the level before it was the other one
                // (written only on a change).
                if let Some(w) = word(rings, p.dir_ring, s)
                    && let Some(c) = cur.get_mut(m)
                {
                    let v = w.load(Ordering::Relaxed);
                    if v & p.dir_fwd != 0 {
                        *c = -1;
                    } else if v & p.dir_rev != 0 {
                        *c = 1;
                    }
                }
            }
        }
        out
    }

    /// [`Renderer::pending`] with every ring at `pos`.
    pub fn pending_at(&self, rings: &[Ring; P], pos: u32) -> [i32; M] {
        self.pending(rings, &[pos; P])
    }

    /// A stop that drops what is not played (lock-out, `Shutdown`, a gate
    /// trip with steps pending): count the steps not played at the
    /// positions `pos` ([`Renderer::pending`]), zero every ring and forget
    /// every motor's state; [`Renderer::arm`] restarts. Returns the steps
    /// dropped (also in [`RingStats::dropped`]).
    pub fn drop_all(&mut self, rings: &[Ring; P], pos: &[u32; P]) -> u32 {
        let n = self
            .pending(rings, pos)
            .iter()
            .fold(0u32, |a, x| a.wrapping_add(x.unsigned_abs()));
        let t = self.base_tick;
        let s = self.base_slot;
        self.arm(rings, t);
        // Keep the slot line (the board re-arms with a new `t_s`).
        self.base_slot = s;
        self.cleared = [s; P];
        self.frontier = [s; P];
        self.stats.dropped = self.stats.dropped.wrapping_add(n);
        n
    }

    /// Nothing placed and unplayed at positions `pos` (an idle gate trip
    /// re-arms silently).
    pub fn idle_at(&self, rings: &[Ring; P], pos: &[u32; P]) -> bool {
        self.pending(rings, pos).iter().all(|x| *x == 0)
    }
}

// ------------------------------------------------------------ decoder

/// The pins as the DMA leaves them, slot by slot: what the host tests and
/// the simulator's pacer see. Applies each ring's word to its port's
/// levels (BSRR: reset bits, then set bits, set winning), reports every
/// STEP edge to the active level with the direction its DIR pin shows, and
/// counts violations of the slot rules (STEP low less than one slot or a
/// period under [`MIN_PERIOD`], a DIR change in the slot of a STEP fall or
/// while STEP is active, a STEP rise in the slot of a DIR change).
#[derive(Clone, Copy, Debug)]
pub struct Decoder<const M: usize, const P: usize> {
    pins: [MotorPins; M],
    /// Pin levels per port (bit = pin).
    level: [u32; P],
    last_rise: [Option<u32>; M],
    last_fall: [Option<u32>; M],
    last_dir: [Option<u32>; M],
    /// Rule violations seen.
    pub violations: u32,
}

impl<const M: usize, const P: usize> Decoder<M, P> {
    /// Every STEP pin inactive, every other pin low.
    pub fn new(pins: [MotorPins; M]) -> Self {
        let mut level = [0u32; P];
        for p in &pins {
            if p.step_on >> 16 != 0
                && let Some(l) = level.get_mut(usize::from(p.step_ring))
            {
                *l |= p.step_on >> 16;
            }
        }
        Self {
            pins,
            level,
            last_rise: [None; M],
            last_fall: [None; M],
            last_dir: [None; M],
            violations: 0,
        }
    }

    fn high(&self, r: u8, bit: u32) -> bool {
        let pin = if bit >> 16 != 0 { bit >> 16 } else { bit };
        self.level.get(usize::from(r)).is_some_and(|l| l & pin != 0)
    }

    /// STEP of `motor` is at its active level.
    pub fn step_active(&self, motor: usize) -> bool {
        self.pins
            .get(motor)
            .is_some_and(|p| self.high(p.step_ring, p.step_on) == (p.step_on >> 16 == 0))
    }

    /// The direction `motor`'s DIR pin shows.
    pub fn dir(&self, motor: usize) -> i8 {
        match self.pins.get(motor) {
            Some(p) if self.high(p.dir_ring, p.dir_fwd) == (p.dir_fwd >> 16 == 0) => 1,
            Some(_) => -1,
            None => 0,
        }
    }

    /// Slot `slot`: `words[r]` is ring `r`'s word, `None` for a ring that
    /// does not play. `step(motor, dir)` per STEP edge to active, in motor
    /// order.
    pub fn play(&mut self, slot: u32, words: &[Option<u32>; P], mut step: impl FnMut(usize, i8)) {
        let mut before_step = [false; M];
        let mut before_dir = [0i8; M];
        for m in 0..M {
            if let (Some(a), Some(d)) = (before_step.get_mut(m), before_dir.get_mut(m)) {
                *a = self.step_active(m);
                *d = self.dir(m);
            }
        }
        for (l, w) in self.level.iter_mut().zip(words.iter()) {
            if let Some(w) = w {
                *l = (*l & !(w >> 16)) | (w & 0xFFFF);
            }
        }
        for m in 0..M {
            let (Some(&was), Some(&was_dir)) = (before_step.get(m), before_dir.get(m)) else {
                continue;
            };
            let now = self.step_active(m);
            let dir = self.dir(m);
            let (Some(lr), Some(lf), Some(ld)) = (
                self.last_rise.get(m).copied(),
                self.last_fall.get(m).copied(),
                self.last_dir.get(m).copied(),
            ) else {
                continue;
            };
            let mut bad = false;
            if dir != was_dir {
                // Hold: at least one slot after the fall, never while
                // STEP is active.
                bad |= lf == Some(slot) || now || was;
                if let Some(x) = self.last_dir.get_mut(m) {
                    *x = Some(slot);
                }
            }
            if now && !was {
                // Setup and least period.
                bad |= self.last_dir.get(m).copied().flatten() == Some(slot);
                bad |= ld == Some(slot);
                bad |= lr.is_some_and(|r| slot.wrapping_sub(r) < MIN_PERIOD);
                bad |= lf == Some(slot);
                if let Some(x) = self.last_rise.get_mut(m) {
                    *x = Some(slot);
                }
                step(m, dir);
            }
            if was
                && !now
                && let Some(x) = self.last_fall.get_mut(m)
            {
                *x = Some(slot);
            }
            if bad {
                self.violations = self.violations.wrapping_add(1);
            }
        }
    }

    /// A CPU write of `words[r]` to ring `r`'s port BSRR outside the
    /// playback (the stop paths' [`step_off_words`]): the levels change,
    /// no slot rule applies and no step is reported (the stop paths only
    /// ever drive STEP inactive).
    pub fn write(&mut self, words: &[u32; P]) {
        for (l, w) in self.level.iter_mut().zip(words.iter()) {
            *l = (*l & !(w >> 16)) | (w & 0xFFFF);
        }
    }
}

// ------------------------------------------------------------ limits

/// Cost model of the precise-dma fill, CPU cycles ([`RingLimit::derive`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingCost {
    /// One step placed: two read-modify-writes in uncached SRAM, the
    /// clamps, the statistics, and the two words' clearing a later tick.
    pub step: u32,
    /// One motor sample with steps: the entry (`Filler::entry`, the
    /// reciprocal) and the render's setup.
    pub sample: u32,
    /// Per moving motor and tick: its evaluation.
    pub motor: u32,
    /// The rest of the motion tick (housekeeping chore, statistics,
    /// guard, the gate retrigger, the NDTR check).
    pub other: u32,
}

/// What a precise-dma build advertises.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingLimit {
    /// Most whole steps per motor per motion tick (the advertised
    /// `max_steps_per_tick`).
    pub steps_per_tick: u32,
    /// The pulse rule's bound: slots per tick over [`MIN_PERIOD`].
    pub pulse_limit: u32,
    /// Motors the bound assumes moving at once.
    pub motors: u32,
    /// Cycles the tick may take.
    pub budget: u32,
    /// The modelled tick at the limit (cycles).
    pub tick_cost: u32,
}

impl RingLimit {
    /// The limit for `motors` moving motors, a motion tick of `tick_slots`
    /// slots and `period` CPU cycles of which the tick may take
    /// `budget_quarters` / 4: the pulse rule's bound, lowered until the
    /// modelled tick fits.
    pub const fn derive(
        cost: RingCost,
        motors: u32,
        tick_slots: u32,
        period: u32,
        budget_quarters: u32,
    ) -> Self {
        let pulse = tick_slots / MIN_PERIOD;
        let budget = (period / 4).saturating_mul(budget_quarters);
        let base = cost
            .other
            .saturating_add(motors.saturating_mul(cost.motor.saturating_add(cost.sample)));
        let mut l = pulse;
        while l > 0
            && base.saturating_add(motors.saturating_mul(l).saturating_mul(cost.step)) > budget
        {
            l = l.saturating_sub(1);
        }
        Self {
            steps_per_tick: l,
            pulse_limit: pulse,
            motors,
            budget,
            tick_cost: base.saturating_add(motors.saturating_mul(l).saturating_mul(cost.step)),
        }
    }

    /// This limit lowered to at most `max` steps per tick, the modelled
    /// tick (`cost`, the model it was derived with) taken at the lowered
    /// limit.
    pub const fn capped(self, cost: RingCost, max: u32) -> Self {
        if self.steps_per_tick <= max {
            return self;
        }
        let per_step = self.motors.saturating_mul(cost.step);
        let dropped = per_step.saturating_mul(self.steps_per_tick.saturating_sub(max));
        Self {
            steps_per_tick: max,
            tick_cost: self.tick_cost.saturating_sub(dropped),
            ..self
        }
    }
}

/// The H7's costs at 400 MHz, **measured on the reworked fill (K-660)
/// with the stack and motion statics in the DTCM (K-665)**: hardware test
/// 380 on the Sovol Zero's H750 (K-671), three motors, steady and
/// reversing, 5 to 25 steps per tick. The typical tick at 5, 10, 16, 21
/// and 25 steps per tick was 4 050, 4 600, 5 400, 6 150 and 6 450 cycles
/// (least squares: 42 to 44 cycles per step per motor, about 3 370 at
/// none); the fill's maximum 44 cycles per step and 390 (reversing) to
/// 500 (steady) per motor-sample at none; one motor at 1000 steps per
/// second (mostly no step in a tick) about 1 200 cycles a tick.
///
/// Fit: per step 45 cycles (measured 42 to 44, rounded up), per sample
/// 500 (the fill maximum's intercept, steady; measured 502 over 5 to 25,
/// so 2 below it), per moving motor 300 and the rest of the tick 1000
/// (together 1 300 against profile a's ~1 200, and with the sample term
/// 3 400 at none on three motors against ~3 370). Only the sums were
/// measured, not the split: one motor (other + motor, ~1 200) and three
/// motors (other + 3 * (motor + sample), ~3 366) are two equations for
/// three unknowns, so 300 per motor and 1000 for the rest are assumed
/// (other splits that fit both: motor 333 / other 867, or motor 500 /
/// other 700 with sample 390). The model is at or above every measured
/// typical tick at three motors only; **the eight-motor value (21, the
/// Octopus H723) is an extrapolation**: the other splits give 7 530 to
/// 7 810 cycles at none against the model's 7 400, and 15 100 to 15 400
/// at 21 against 14 960 (decision 7's line is 15 000), and the most
/// cautious split (other 700, motor 500, sample 500) gives 17 to 18. The
/// H723 image has never run.
/// The model is within 1 % of the typical tick at 5 steps per tick and
/// up to 5 % above it at 25 (the measured curve bends down slightly
/// above 16). The old fill's numbers were step 175, sample 1000, motor
/// 400, other 2000 (hardware tests 374 and 376, K-659).
pub const H7_DMA_COST: RingCost = RingCost {
    step: 45,
    sample: 500,
    motor: 300,
    other: 1000,
};

/// DIR hold, slots: [`Renderer::render`] writes a DIR change at least
/// this long after the motor's last STEP set (one slot after its fall),
/// plus [`SKEW`] when DIR and STEP are on different rings.
pub const DIR_HOLD: u32 = MIN_PERIOD;
/// DIR setup, slots: [`Renderer::render`] places the next STEP set at
/// least this long after a DIR change, plus [`SKEW`] across rings.
pub const DIR_SETUP: u32 = 1;

/// The DIR skew of a motor in [`Renderer::render`]: [`SKEW`] when its DIR
/// pin is on another ring (GPIO port) than its STEP pin, else 0.
pub const fn dir_skew(cross_port: bool) -> u32 {
    if cross_port { SKEW } else { 0 }
}

/// The least gap, in slots, between a motor's last STEP set before a
/// reversal and its first after it: the hold and the setup, each with the
/// skew ([`Renderer::render`]). Against [`MIN_PERIOD`] in one direction.
pub const fn reversal_gap(cross_port: bool) -> u32 {
    DIR_HOLD
        .saturating_add(DIR_SETUP)
        .saturating_add(dir_skew(cross_port).saturating_mul(2))
}

/// The reversal rule (user decision 2026-12-12, amending decision 7; the
/// analysis of K-702): the most steps per tick a motor can take in a tick
/// of `tick_slots` slots that also holds one reversal, so a stream that
/// reverses every tick at the limit never builds a backlog. `n` steps
/// with one reversal take `(n - 1) * MIN_PERIOD + reversal_gap` slots of
/// the tick's `tick_slots`: `floor((tick_slots - (reversal_gap -
/// MIN_PERIOD)) / MIN_PERIOD)`. On the H7's 50 slots: 21 with DIR on
/// another port than STEP, 24 on the same port. One step above it a
/// stream reversing every tick falls behind every tick until its steps
/// pass the ring's horizon (`StepRingOverflow`). A device's limit takes
/// `cross_port` = any driven motor has DIR on another port than STEP.
pub const fn reversal_limit(tick_slots: u32, cross_port: bool) -> u32 {
    let extra = reversal_gap(cross_port).saturating_sub(MIN_PERIOD);
    tick_slots.saturating_sub(extra) / MIN_PERIOD
}

/// Slots per motion tick of an H7 precise-dma build: 20 kHz (user
/// decision 5), 1 us slots (decision 4).
pub const H7_TICK_SLOTS: u32 = 50;
/// CPU cycles per H7 motion tick (400 MHz, 50 us).
pub const H7_TICK_CYCLES: u32 = 20_000;
/// Device ticks per slot on the H7 (8 MHz device tick, 1 us slot).
pub const H7_SLOT_TICKS: u32 = 8;

/// The advertised limit of an H7 precise-dma build with `motors` driven
/// motors, `cross_port` when any of them has its DIR pin on another GPIO
/// port than its STEP pin: the pulse rule's 25, lowered if the cost model
/// puts the tick at the limit above 3/4 of the period (user decision 7),
/// and to the reversal rule ([`reversal_limit`]: 21 cross-port, 24
/// same-port; user decision 2026-12-12). The cost model alone gives 25
/// for one to seven motors and 21 for eight, so with today's constants
/// the reversal rule decides: 21 cross-port, 24 same-port, at every
/// motor count up to eight.
pub const fn h7_dma(motors: u32, cross_port: bool) -> RingLimit {
    h7_dma_model(motors).capped(H7_DMA_COST, reversal_limit(H7_TICK_SLOTS, cross_port))
}

/// [`h7_dma`] without the reversal rule: what the cost model and the
/// pulse rule alone allow.
pub const fn h7_dma_model(motors: u32) -> RingLimit {
    RingLimit::derive(H7_DMA_COST, motors, H7_TICK_SLOTS, H7_TICK_CYCLES, 3)
}

/// Per sample of a joined group (not per member), on top of the
/// schedule's `sample` and `motor`, in cycles: an ESTIMATE, not measured.
/// [`Renderer::render_group`]'s fixed work per group: the pass over the
/// tracks collecting the members' last step and DIR (eight tracks, about
/// 5 cycles each: 40), the DIR words ORed per ring on a change (five
/// rings at about 8: 40) and the members' tracks set afterwards (about
/// 20). The placement repeated per STEP ring is charged by `step` per
/// placement ([`h7_dma_grouped`]).
pub const H7_DMA_GROUP_SAMPLE: u32 = 100;

/// The limit of an H7 precise-dma build in a grouping with `schedules`
/// schedules (joined groups and ungrouped driven motors), `placements`
/// step placements per step of every schedule (one per ring carrying a
/// STEP pin of the schedule: a group whose members' STEP pins are on
/// three ports places each step three times) and `joined` joined groups:
/// the fill's model with `sample` and `motor` per schedule,
/// [`H7_DMA_GROUP_SAMPLE`] per joined group and `step` per placement,
/// within 3/4 of the period, capped by the pulse rule and the reversal
/// rule ([`h7_dma`]'s rules; every schedule assumed to move at the
/// limit, user decision 2026-12-20). With every motor its own schedule
/// (`schedules = placements = motors`, `joined = 0`) it is
/// [`h7_dma`]`(motors, cross_port)`.
pub const fn h7_dma_grouped(schedules: u32, placements: u32, joined: u32, cross_port: bool) -> u32 {
    let c = H7_DMA_COST;
    let budget = (H7_TICK_CYCLES / 4).saturating_mul(3);
    let base = c
        .other
        .saturating_add(schedules.saturating_mul(c.motor.saturating_add(c.sample)))
        .saturating_add(joined.saturating_mul(H7_DMA_GROUP_SAMPLE));
    let pulse = H7_TICK_SLOTS / MIN_PERIOD;
    let rev = reversal_limit(H7_TICK_SLOTS, cross_port);
    let mut l = if pulse < rev { pulse } else { rev };
    while l > 0 && base.saturating_add(placements.saturating_mul(l).saturating_mul(c.step)) > budget
    {
        l -= 1;
    }
    l
}

const _: () = {
    let mut m = 1;
    while m <= MAX_MOTORS as u32 {
        assert!(h7_dma_grouped(m, m, 0, true) == h7_dma(m, true).steps_per_tick);
        assert!(h7_dma_grouped(m, m, 0, false) == h7_dma(m, false).steps_per_tick);
        m += 1;
    }
};

const _: () = assert!(h7_dma_model(3).steps_per_tick == 25);
const _: () = assert!(reversal_limit(H7_TICK_SLOTS, true) == 21);
const _: () = assert!(reversal_limit(H7_TICK_SLOTS, false) == 24);
// The Sovol Zero: three motors, X with DIR on PD7 and STEP on PE1.
const _: () = assert!(h7_dma(3, true).steps_per_tick == 21);

#[cfg(test)]
#[path = "step_ring_tests.rs"]
mod tests;
