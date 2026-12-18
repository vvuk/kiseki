// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The RP2040's run-word step output (`step-output "precise-pio"`,
//! `docs/proposals/rp2040-pio-step-redesign.md` section 6): the PIO
//! program, the word format and the encoder that turns one sample's
//! steps into words. Pure: no registers; `kiseki-fw-rp` writes the words
//! into the state machines' TX FIFOs, the host tests run them on an
//! interpreter of the PIO (`pio_run_tests.rs`).
//!
//! **One state machine per motor**, all running [`PROGRAM`] (17 of PIO0's
//! 32 instruction words). Clock divider 1: a PIO cycle is a system cycle
//! (8 ns at 125 MHz). STEP is the side-set pin (`SIDESET_COUNT` 1, no
//! enable bit, so 4 delay bits remain: RP2040 datasheet build
//! 4c5ccacb2c2f, 3.4.1, printed p. 312), DIR the one `out` pin
//! (`OUT_BASE` = DIR, `OUT_COUNT` 1). Shift right, autopull off, TX FIFO
//! joined to 8 words (3.5.3, printed p. 322).
//!
//! **Words.** A run is a wait, the DIR level, then `n` steps equally
//! spaced:
//!
//! | word | bits | field |
//! |---|---|---|
//! | R | 0..=14 | `W`: cycles before the DIR point, less [`DIR_AT`] |
//! | | 15 | DIR level |
//! | | 16..=20 | `n`: steps in the run, 0..=31 |
//! | | 21..=31 | zero |
//! | P (only when `n > 0`) | 0..=13 | `S`: cycles from the DIR point to the first rising edge, less 7 |
//! | | 16..=29 | `I`: step period less [`LOOP`] |
//!
//! Bits 14, 15, 30 and 31 of P are zero ([`Encoder`] never sets them);
//! the program reads 16 bits for `S` and `I`, so a malformed P word can
//! reach 65 535 there (the dead-man's bound for any words, below).
//!
//! **Cycle accounting** (cycle 0: the `pull` that takes R; every
//! instruction takes one cycle plus its delay, 3.4.1):
//!
//! | quantity | cycles |
//! |---|---|
//! | a run without steps | `W + 6` ([`RUN_IDLE`]) |
//! | DIR written (`out pins, 1`) | `W + 3` ([`DIR_AT`]) |
//! | first rising edge | `W + S + 10` ([`FIRST_EDGE`]) |
//! | step period | `I + 67` ([`LOOP`]) |
//! | STEP high | 64 ([`HIGH`]): four instructions of 1 + 15 delay |
//! | last rising edge to the next `pull` | 64 (STEP falls with it) |
//!
//! So a run with `n` steps lasts `W + S + 10 + (n - 1)(I + 67) + 64`
//! cycles from its `pull` to the next. Every wait is a `jmp x--` loop of
//! `X + 1` cycles (the branch is taken while X was non-zero before the
//! decrement, 3.4.2, printed p. 313), so the encoder places every edge to
//! the cycle and absorbs the instructions' own cycles in `W`, `S` and `I`.
//!
//! **STEP is never left high.** Side-set takes effect in the first cycle
//! of its instruction, even one that stalls (3.2.4, printed p. 309). The
//! only `side 1` instructions are the four of the high phase, none of
//! which can stall (`nop` = `mov y, y`, and a `jmp`); both `pull`s carry
//! `side 0`. A machine whose FIFO runs empty therefore stalls at a
//! `pull` with STEP low, at the end of a run (address 0) or, only if R
//! was written without its P, after the DIR point (address 7). A
//! machine stopped by a CTRL write at any other address keeps its pin
//! latch; the halt ([`EXEC_JMP_TOP`]) drives STEP low.
//!
//! **The encoder** ([`Encoder`]) keeps per motor `cursor`, the cycle at
//! which the machine pulls its next R, on a wrapping 32-bit cycle count
//! whose origin is the arm (all comparisons are differences, so the wrap
//! every 34 s is harmless). A sample's steps come from
//! [`crate::step_interval::Filler::entry`] (the ideal times every precise
//! output uses: equally spaced along the sample's chord), converted to
//! cycles by [`place`] with one multiply each (no division). Step `i`
//! of a run lands at `r1 + i (I + 67)`; the period rounded to whole cycles
//! costs at most half a cycle per step, so at most 12 cycles (96 ns) at
//! the 25th step, plus half a cycle for `r1`; each sample starts afresh
//! from its own `r1`, so nothing accumulates across samples.
//!
//! Rules (as the G0's `step_interval::PlayTiming`): STEP high 512 ns
//! (fixed by the program), consecutive rising edges of a motor at least
//! 2 us apart ([`Rules::min_period`]), DIR written at least 1 us after
//! the motor's last falling edge and at least 1 us before its next rising
//! edge. A step that a rule moves is counted ([`Counters::moved`]); one
//! later than its window's end plus 2.5 us is counted late.
//!
//! **Which split.** The gap from the cursor to the first rising edge is
//! `W + S + 10`. `S` takes as much of it as fits (up to 16 383 cycles),
//! `W` the rest, so that P is pulled early in the run; on a direction
//! change `W` covers at least the DIR hold and `S` at least the DIR setup.
//! A gap longer than `W` and `S` together (393 us) is first spent in runs
//! without steps.
//!
//! **Tail.** A run ends 64 cycles after its last rising edge, possibly
//! long before its window ends. When the rest of the window is at least
//! [`Rules::min_run`] (10 us), a run without steps follows up to the
//! window's end, so the machine holds the window's whole length and the
//! next tick's words arrive before it needs them. Motors without samples
//! are filled the same way up to a horizon the caller gives
//! ([`Encoder::fill`]). Such a run ends [`FIRST_EDGE`] cycles before its
//! target, so that a step whose ideal time is the next window's very
//! start (a backward step from a whole position) still has its cycle: a
//! run's first rising edge is at least 10 cycles after its `pull`.
//!
//! **Two paths, one result.** The common sample (same direction, 1 to 31
//! steps, the period within the rules, the first step within `S` of the
//! cursor and not held back by a rule, room for three words) takes a
//! straight path; every other sample the general one. The straight path
//! writes exactly the words the general path would and leaves the same
//! state (tested against it on random samples).
//!
//! **FIFO room.** The encoder counts each FIFO's free words from the
//! level read at the tick's start ([`Encoder::begin`]): the machine only
//! takes words meanwhile, so the count is never too high. It writes a
//! run's R and P together or not at all; a sample that does not fit is
//! not written, counted in [`Counters::lost`] (the cursor stays, so the
//! next run's wait covers the gap). It never writes to a full FIFO. A
//! FIFO can hold all 8 words after a tick with two samples for a motor
//! (catch-up); the room check is what keeps it there.
//!
//! **Stall.** A cursor at or before the present cycle means the machine
//! may have reached its `pull` with nothing to take: it stalls there
//! (step count unchanged: every step before it played, none after it).
//! The next write starts it again at once; the encoder moves its cursor
//! to the present cycle plus [`REANCHOR`] (counted in
//! [`Counters::rearms`]), so its timeline follows the device clock again,
//! to within about 0.6 us (the present cycle's resolution, a device tick
//! in `kiseki-fw-rp`, and the time from that read to the store). The
//! pulse rules do not depend on that estimate. The holds (least period,
//! DIR hold) count from the machine's `pull` of the next R, never from a
//! cycle of the encoder's timeline, and only the runs the machine plays
//! use them up; a re-anchor leaves them as they are. The machine pulls no
//! earlier than its last run's end, so every gap after the last emitted
//! edge is at least the rule's, however late or early the real restart
//! is against the estimate, and after any number of re-anchors. A
//! restarted motor's first step can therefore come up to one least period
//! (1.5 us) later than the rule alone needs.

use crate::step_interval::Entry;

// ------------------------------------------------------------ program

/// The program, at offset 0 of the PIO's instruction memory (its `jmp`
/// targets are absolute). Each word: opcode (bits 15..13), side-set
/// (bit 12) and delay (bits 11..8), then the operands (Table 373, 3.4.1,
/// printed p. 312; `jmp` 3.4.2, `out` 3.4.5, `pull` 3.4.7, `mov` 3.4.8,
/// printed pp. 313-318).
///
/// ```text
///  0 top:  pull block        side 0        ; R (stalls here: STEP low)
///  1       out x, 15         side 0        ; X = W
///  2 w1:   jmp x-- w1        side 0        ; W + 1 cycles
///  3       out pins, 1       side 0        ; DIR
///  4       out y, 5          side 0        ; Y = n
///  5       jmp !y top        side 0        ; a run without steps ends
///  6       jmp y-- 7         side 0        ; Y = n - 1
///  7       pull block        side 0        ; P
///  8       out x, 16         side 0        ; X = S
///  9 w2:   jmp x-- w2        side 0        ; S + 1 cycles
/// 10 hi:   nop               side 1 [15]   ; rising edge
/// 11       nop               side 1 [15]
/// 12       nop               side 1 [15]
/// 13       jmp !y top        side 1 [15]   ; 64 cycles high; last: to top
/// 14       mov x, osr        side 0        ; falling edge; X = I
/// 15 w3:   jmp x-- w3        side 0        ; I + 1 cycles
/// 16       jmp y-- hi        side 0        ; Y > 0 here: next step
/// ```
///
/// After `out x, 16` the OSR holds P shifted right by 16, i.e. `I` with
/// zeros above (bits 30 and 31 of P are zero), and `mov x, osr` reloads
/// it for every step. Wrap: 16 back to 0 (`jmp y-- hi` falls through only
/// with Y = 0, which `jmp !y top` before it excludes).
pub const PROGRAM: [u16; 17] = [
    0x80A0, // pull block            100 00000 1 0 1 00000
    0x602F, // out x, 15             011 00000 001 01111
    0x0042, // jmp x-- 2             000 00000 010 00010
    0x6001, // out pins, 1           011 00000 000 00001
    0x6045, // out y, 5              011 00000 010 00101
    0x0060, // jmp !y 0              000 00000 011 00000
    0x0087, // jmp y-- 7             000 00000 100 00111
    0x80A0, // pull block            100 00000 1 0 1 00000
    0x6030, // out x, 16             011 00000 001 10000
    0x0049, // jmp x-- 9             000 00000 010 01001
    0xBF42, // nop side 1 [15]       101 1 1111 010 00 010 (mov y, y)
    0xBF42, // nop side 1 [15]
    0xBF42, // nop side 1 [15]
    0x1F60, // jmp !y 0 side 1 [15]  000 1 1111 011 00000
    0xA027, // mov x, osr            101 00000 001 00 111
    0x004F, // jmp x-- 15            000 00000 010 01111
    0x008A, // jmp y-- 10            000 00000 100 01010
];
/// `EXECCTRL.WRAP_BOTTOM`.
pub const WRAP_BOTTOM: u8 = 0;
/// `EXECCTRL.WRAP_TOP`.
pub const WRAP_TOP: u8 = 16;
/// `PINCTRL.SIDESET_COUNT`: STEP, no enable bit (4 delay bits left).
pub const SIDESET_COUNT: u8 = 1;
/// Addresses of the two `pull`s: a stalled machine is at one of them.
pub const PULL_R: u8 = 0;
/// See [`PULL_R`].
pub const PULL_P: u8 = 7;
/// Addresses of the high phase (STEP high while the machine is here).
pub const HIGH_PHASE: core::ops::RangeInclusive<u8> = 10..=13;

/// `jmp 0 side 0`, executed through `SMx_INSTR`: program counter to `top`
/// and STEP low (the side-set applies to an executed instruction too).
/// Used at the arm and at a halt (3.5.7; `SMx_INSTR` executes also while
/// the machine is disabled: CTRL, 3.7, Table 377, printed p. 356).
pub const EXEC_JMP_TOP: u16 = 0x0000;
/// `set pindirs, 1 side 0` (`SET_BASE` = the pin, `SET_COUNT` 1): the
/// pin a PIO output; STEP low by the side-set.
pub const EXEC_SET_PINDIRS_1: u16 = 0xE081;
/// `set pins, 0 side 0`.
pub const EXEC_SET_PINS_0: u16 = 0xE000;
/// `set pins, 1 side 0`.
pub const EXEC_SET_PINS_1: u16 = 0xE001;

// ------------------------------------------------------------ cycles

/// Cycles of a run without steps beyond its `W`.
pub const RUN_IDLE: u32 = 6;
/// Cycle of the DIR write after `pull`, beyond `W`.
pub const DIR_AT: u32 = 3;
/// Cycle of the first rising edge beyond `W + S`.
pub const FIRST_EDGE: u32 = 10;
/// Step period beyond `I`.
pub const LOOP: u32 = 67;
/// STEP high, and the last rising edge to the next `pull`.
pub const HIGH: u32 = 64;
/// Largest `W` (15 bits).
pub const W_MAX: u32 = 0x7FFF;
/// Largest `S` and `I` the encoder writes (14 bits).
pub const S_MAX: u32 = 0x3FFF;
/// See [`S_MAX`].
pub const I_MAX: u32 = 0x3FFF;
/// Most steps in one run (5 bits).
pub const N_MAX: u32 = 31;
/// Words of a joined TX FIFO.
pub const FIFO: u32 = 8;
/// Most motors (state machines of one PIO block).
pub const MAX_MOTORS: usize = 4;
/// A stalled machine's cursor moves to the present cycle plus this: the
/// middle of the window in which the machine really restarts. The present
/// cycle comes from the device tick (read up to one tick, 125 cycles,
/// after that tick began), and the restarting word is stored a few tens of
/// cycles after the read (`kiseki-fw-rp` reads it right before the
/// encoder runs): the restart lies between the present cycle plus about
/// 30 and plus about 160 cycles. Only the timing of the restarted
/// timeline depends on it, to within about 0.6 us; the pulse rules do not
/// (module doc, "Stall").
pub const REANCHOR: u32 = 94;

/// R: wait, DIR level, steps.
#[inline(always)]
pub const fn r_word(w: u32, level: bool, n: u32) -> u32 {
    (w & W_MAX) | (level as u32) << 15 | (n & N_MAX) << 16
}

/// P: first-edge wait and period, both less the program's own cycles.
#[inline(always)]
pub const fn p_word(s: u32, i: u32) -> u32 {
    (s & S_MAX) | (i & I_MAX) << 16
}

// ------------------------------------------------------------ rules

/// The pulse rules in cycles (from the cycles per device tick, one
/// device tick being 1 us). Only [`Rules::for_cycles_per_us`] makes one,
/// so the relations the encoder relies on always hold: `min_period` at
/// least [`LOOP`] and at most [`I_MAX`] `+ LOOP`, `min_run` at least the
/// two holds (`min_period - HIGH` and `dir_setup`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rules {
    min_period: u32,
    dir_setup: u32,
    late_slack: u32,
    min_run: u32,
}

impl Rules {
    /// For `cpt` cycles per 1 us device tick (`8..=127`; `None`
    /// outside: [`place`]'s products must fit 32 bits and the rules the
    /// program's own minimum period).
    pub const fn for_cycles_per_us(cpt: u32) -> Option<Self> {
        if cpt < 8 || cpt > 127 {
            return None;
        }
        let r = Self {
            min_period: cpt.wrapping_mul(2),
            dir_setup: cpt,
            late_slack: cpt.wrapping_mul(5) / 2,
            min_run: cpt.wrapping_mul(10),
        };
        if r.min_period < LOOP || r.dir_setup < 7 {
            return None;
        }
        Some(r)
    }

    /// Least time between two rising edges of a motor (2 us).
    pub const fn min_period(&self) -> u32 {
        self.min_period
    }

    /// DIR written at least this long after the motor's last falling edge
    /// and before its next rising edge (1 us).
    pub const fn dir_setup(&self) -> u32 {
        self.dir_setup
    }

    /// A step later than its window's end plus this is late (2.5 us).
    pub const fn late_slack(&self) -> u32 {
        self.late_slack
    }

    /// Shortest run without steps written as a tail or a fill (10 us).
    pub const fn min_run(&self) -> u32 {
        self.min_run
    }
}

// ------------------------------------------------------------ encoder

/// One sample's steps in cycles ([`place`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placed {
    /// Cycle of the first step's ideal rising edge.
    pub first: u32,
    /// Ideal step period in cycles (rounded; meaningless with one step).
    pub period: u32,
    /// Cycle the sample's window ends.
    pub end: u32,
    /// Steps (magnitude).
    pub n: u32,
}

/// `e` in cycles: device tick `t` is cycle `(t - t0) cpt - off` (`t0`
/// the arm's device tick, `off` the machines' start after it). One
/// multiply per field, rounded to the nearest cycle: `frac` and
/// `interval` are Q.16 device ticks, `cpt <= 127`, `interval` is clamped
/// to 2^25 (a period of 512 device ticks, far above any with two steps
/// in a sample), so every product fits 32 bits.
#[inline(always)]
pub fn place(e: &Entry, t0: u32, off: u32, cpt: u32) -> Placed {
    let at = |t: u32| t.wrapping_sub(t0).wrapping_mul(cpt).wrapping_sub(off);
    let frac = (u32::from(e.frac).wrapping_mul(cpt).wrapping_add(0x8000)) >> 16;
    let period = (e
        .interval
        .min(1 << 25)
        .wrapping_mul(cpt)
        .wrapping_add(0x8000))
        >> 16;
    Placed {
        first: at(e.first).wrapping_add(frac),
        period,
        end: at(e.end),
        n: u32::from(e.steps.unsigned_abs()),
    }
}

/// The encoder's counters since boot (wrapping).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    /// Steps written.
    pub steps: u32,
    /// Steps a rule moved from their ideal time.
    pub moved: u32,
    /// Steps of runs whose last step is later than its window's end plus
    /// [`Rules::late_slack`] (counted per run).
    pub late: u32,
    /// DIR changes written.
    pub dir_changes: u32,
    /// Steps not written: no FIFO room, or the output not armed.
    pub lost: u32,
    /// Stalled machines started again ([`REANCHOR`]).
    pub rearms: u32,
    /// Most words one FIFO held after a tick's writes (an upper bound: the
    /// level read at the tick's start plus the words written since). A
    /// catch-up tick can fill a FIFO: 8 of 8 is within the rule (the
    /// encoder never writes to a full FIFO).
    pub fifo_max: u32,
}

/// What the encoder writes to: the TX FIFO of motor `m`'s machine.
pub trait TxFifo {
    /// Push `word` (the encoder has checked the room).
    fn push(&mut self, m: usize, word: u32);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Track {
    /// Cycle of the next `pull` of R (the encoder's timeline).
    cursor: u32,
    /// The next rising edge no earlier than this many cycles after the
    /// machine's `pull` of the next R (the least period after the last
    /// one). Measured from the pull, not from a cycle: see "Stall".
    rise_hold: u32,
    /// The DIR point no earlier than this many cycles after that pull (the
    /// DIR hold after the last falling edge).
    dir_hold: u32,
    /// Free words in the FIFO (a lower bound).
    room: u32,
    /// DIR level the machine drives.
    level: bool,
}

impl Track {
    const fn new() -> Self {
        Self {
            cursor: 0,
            rise_hold: 0,
            dir_hold: 0,
            room: 0,
            level: false,
        }
    }

    /// The cursor moved on by `d` cycles of runs without steps (which the
    /// machine plays: the holds run down with them).
    #[inline(always)]
    fn advance(&mut self, d: u32) {
        self.cursor = self.cursor.wrapping_add(d);
        self.rise_hold = self.rise_hold.saturating_sub(d);
        self.dir_hold = self.dir_hold.saturating_sub(d);
    }
}

/// The run-word encoder for `M` motors at `CPT` cycles per device tick
/// (module doc). The rules are compile-time constants of `CPT`
/// ([`Encoder::RULES`]), so the encoder's comparisons take them as
/// immediates. `repr(C)`, counters and tracks first: the fields the
/// straight path touches sit at small offsets from the encoder.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct Encoder<const M: usize, const CPT: u32> {
    /// Counters up to the last [`Encoder::begin`] (`fifo_max` of the
    /// present tick is folded in by [`Encoder::stats`]).
    counted: Counters,
    tracks: [Track; M],
    /// [`Encoder::arm`] has run: before it the tracks' zero room is the
    /// stand-in that blocks writes, not a FIFO level.
    armed: bool,
}

impl<const M: usize, const CPT: u32> Default for Encoder<M, CPT> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const M: usize, const CPT: u32> Encoder<M, CPT> {
    /// The rules for `CPT` ([`Rules::for_cycles_per_us`]; a `CPT` it
    /// refuses is a build error in [`Encoder::new`]).
    pub const RULES: Rules = match Rules::for_cycles_per_us(CPT) {
        Some(r) => r,
        None => Rules {
            min_period: 0,
            dir_setup: 0,
            late_slack: 0,
            min_run: 0,
        },
    };

    /// Every FIFO full until [`Encoder::arm`] (nothing is written before
    /// it).
    pub const fn new() -> Self {
        const { assert!(Rules::for_cycles_per_us(CPT).is_some()) };
        Self {
            tracks: [Track::new(); M],
            counted: Counters {
                steps: 0,
                moved: 0,
                late: 0,
                dir_changes: 0,
                lost: 0,
                rearms: 0,
                fifo_max: 0,
            },
            armed: false,
        }
    }

    /// The rules in force.
    pub const fn rules(&self) -> Rules {
        Self::RULES
    }

    /// The counters, this tick's FIFO levels included.
    pub fn stats(&self) -> Counters {
        let mut s = self.counted;
        if self.armed {
            for t in &self.tracks {
                Self::fold(&mut s, t);
            }
        }
        s
    }

    /// The level of `t`'s FIFO after this tick's writes (`FIFO - room`:
    /// room only shrinks during a tick, so this is its highest) into
    /// `s.fifo_max`. Without a write it is the level read at the tick's
    /// start, never above the last tick's.
    #[inline(always)]
    fn fold(s: &mut Counters, t: &Track) {
        let held = FIFO.wrapping_sub(t.room);
        if held > s.fifo_max {
            s.fifo_max = held;
        }
    }

    /// The machines are about to start at cycle 0 with empty FIFOs, motor
    /// `m` driving DIR level `levels[m]`.
    pub fn arm(&mut self, levels: [bool; M]) {
        for (t, l) in self.tracks.iter_mut().zip(levels) {
            // The last tick's writes before a halt; nothing before the
            // first arm.
            if self.armed {
                Self::fold(&mut self.counted, t);
            }
            *t = Track::new();
            t.level = l;
            t.room = FIFO;
        }
        self.armed = true;
    }

    /// A tick's start (after [`Encoder::arm`]): `levels[m]` words in motor
    /// `m`'s FIFO.
    pub fn begin(&mut self, levels: [u32; M]) {
        for (t, l) in self.tracks.iter_mut().zip(levels) {
            Self::fold(&mut self.counted, t);
            t.room = FIFO.wrapping_sub(l.min(FIFO));
        }
    }

    /// Motor `m`'s cursor (cycle of its next `pull`).
    pub fn cursor(&self, m: usize) -> Option<u32> {
        self.tracks.get(m).map(|t| t.cursor)
    }

    /// Steps not written another way (the output not armed).
    pub fn not_written(&mut self, n: u32) {
        self.counted.lost = self.counted.lost.wrapping_add(n);
    }

    /// One word into motor `m`'s FIFO (room checked by the caller).
    #[inline(always)]
    fn put<F: TxFifo>(t: &mut Track, io: &mut F, m: usize, word: u32) {
        io.push(m, word);
        t.room = t.room.wrapping_sub(1);
    }

    /// A cursor at or before `now` (the present cycle): the machine may be
    /// stalled at its `pull`; it starts on the next word. The cursor moves
    /// to where the restart is expected ([`REANCHOR`]). The holds stay as
    /// they are: they count from the machine's pull, which comes no
    /// earlier than the end of its last run, so they hold whenever the
    /// pull really happens (module doc, "Stall").
    #[inline(always)]
    fn reanchor(t: &mut Track, stats: &mut Counters, now: u32) {
        if now.wrapping_sub(t.cursor) as i32 >= 0 {
            t.cursor = now.wrapping_add(REANCHOR);
            stats.rearms = stats.rearms.wrapping_add(1);
        }
    }

    /// Runs without steps on motor `m` up to [`FIRST_EDGE`] cycles before
    /// cycle `to` (so a step due right at `to` can still be placed at its
    /// time), each at least [`Rules::min_run`] long, as far as the FIFO
    /// has room.
    #[inline(always)]
    fn idle_to<F: TxFifo>(t: &mut Track, rules: Rules, io: &mut F, m: usize, to: u32) {
        let to = to.wrapping_sub(FIRST_EDGE);
        // At most a few passes: one per 262 us.
        for _ in 0..4 {
            let gap = to.wrapping_sub(t.cursor);
            if (gap as i32) < rules.min_run as i32 || t.room == 0 {
                return;
            }
            let len = gap.min(W_MAX.wrapping_add(RUN_IDLE));
            let level = t.level;
            Self::put(t, io, m, r_word(len.wrapping_sub(RUN_IDLE), level, 0));
            t.advance(len);
        }
    }

    /// Fill motor `m` with runs without steps up to cycle `to` (`now` the
    /// present cycle). A motor already past it is left alone. The common
    /// case (one word, or none) is straight, inlined into the caller; a
    /// gap above one word's run takes [`Encoder::fill_long`].
    #[inline(always)]
    pub fn fill<F: TxFifo>(&mut self, io: &mut F, m: usize, to: u32, now: u32) {
        let r = Self::RULES;
        const {
            assert!(
                Self::RULES.min_run >= Self::RULES.min_period.saturating_sub(HIGH)
                    && Self::RULES.min_run >= Self::RULES.dir_setup
            )
        };
        let Some(t) = self.tracks.get_mut(m) else {
            return;
        };
        Self::reanchor(t, &mut self.counted, now);
        let (cursor, room) = (t.cursor, t.room);
        let gap = to.wrapping_sub(FIRST_EDGE).wrapping_sub(cursor);
        if (gap as i32) < r.min_run as i32 || room == 0 {
            return;
        }
        if gap <= W_MAX.wrapping_add(RUN_IDLE) {
            // `idle_to`'s one pass: the run uses up both holds (`min_run`
            // is above them).
            io.push(m, r_word(gap.wrapping_sub(RUN_IDLE), t.level, 0));
            t.cursor = cursor.wrapping_add(gap);
            t.rise_hold = 0;
            t.dir_hold = 0;
            t.room = room.wrapping_sub(1);
            return;
        }
        self.fill_long(io, m, to);
    }

    /// [`Encoder::fill`] for a gap of more than one run (after an arm or a
    /// re-anchor).
    #[inline(never)]
    fn fill_long<F: TxFifo>(&mut self, io: &mut F, m: usize, to: u32) {
        if let Some(t) = self.tracks.get_mut(m) {
            Self::idle_to(t, Self::RULES, io, m, to);
        }
    }

    /// One sample of motor `m`: `p` its steps in cycles, `level` the DIR
    /// level of its direction, `now` the present cycle. Writes R and P per
    /// run of up to [`N_MAX`] steps (and runs without steps before a long
    /// gap and after the last step, module doc). `false` when not every
    /// step was written (no FIFO room: counted in [`Counters::lost`]).
    #[inline(always)]
    pub fn sample<F: TxFifo>(
        &mut self,
        io: &mut F,
        m: usize,
        p: &Placed,
        level: bool,
        now: u32,
    ) -> bool {
        self.sample_with(io, m, p, level, now, true)
    }

    /// [`Encoder::sample`], with the straight path or (`fast` false, the
    /// tests' reference) the general one only.
    #[inline(always)]
    fn sample_with<F: TxFifo>(
        &mut self,
        io: &mut F,
        m: usize,
        p: &Placed,
        level: bool,
        now: u32,
        fast: bool,
    ) -> bool {
        if m >= M {
            self.counted.lost = self.counted.lost.wrapping_add(p.n);
            return false;
        }
        if p.n == 0 {
            return true;
        }
        if fast && self.straight(io, m, p, level, now) {
            return true;
        }
        self.general(io, m, p, level, now)
    }

    /// The common sample, written without the general path's loops: the
    /// same direction as the machine's, 1 to [`N_MAX`] steps, the period
    /// within the rules and the program's field, the first step no earlier
    /// than the holds allow and within `S` of the cursor, room for R, P
    /// and a tail. Writes exactly the words [`Encoder::general`] writes
    /// for such a sample and leaves the same state (tested against it);
    /// for any other sample it writes nothing and returns `false` (the
    /// re-anchor, which both paths make first, may have moved the cursor:
    /// a second one changes nothing). Out of line, as the general path:
    /// each keeps its few values in registers.
    #[inline(never)]
    fn straight<F: TxFifo>(
        &mut self,
        io: &mut F,
        m: usize,
        p: &Placed,
        level: bool,
        now: u32,
    ) -> bool {
        let r = Self::RULES;
        // A tail of at least `min_run` uses up both holds.
        const {
            assert!(
                Self::RULES.min_run >= Self::RULES.min_period.saturating_sub(HIGH)
                    && Self::RULES.min_run >= Self::RULES.dir_setup
            )
        };
        // Opaque: the encoder is a static, whose address the compiler
        // would otherwise fold into every field's address (a literal load
        // each); through a register, the fields are small offsets.
        let this = core::hint::black_box(self);
        let Some(t) = this.tracks.get_mut(m) else {
            return false;
        };
        Self::reanchor(t, &mut this.counted, now);
        // Locals, one store each at the end: the compiler keeps them in
        // registers.
        let (n, first) = (p.n, p.first);
        let period = if n == 1 { r.min_period } else { p.period };
        let (cursor, room) = (t.cursor, t.room);
        if level != t.level
            || n > N_MAX
            || room < 3
            || period < r.min_period
            || period > I_MAX.wrapping_add(LOOP)
        {
            return false;
        }
        // From the cursor to the first rising edge: at least the holds'
        // `least`, at most `S_MAX + FIRST_EDGE` (`W` = 0). One unsigned
        // compare (a first step before `least`, or before the cursor,
        // wraps above the range).
        let g = first.wrapping_sub(cursor);
        let least = FIRST_EDGE.max(t.rise_hold);
        if g.wrapping_sub(least) > S_MAX.wrapping_add(FIRST_EDGE).wrapping_sub(least) {
            return false;
        }
        io.push(m, r_word(0, level, n));
        io.push(
            m,
            p_word(g.wrapping_sub(FIRST_EDGE), period.wrapping_sub(LOOP)),
        );
        let c = &mut this.counted;
        c.steps = c.steps.wrapping_add(n);
        let last = first.wrapping_add(n.wrapping_sub(1).wrapping_mul(period));
        let end = p.end;
        if last.wrapping_sub(end.wrapping_add(r.late_slack)) as i32 > 0 {
            c.late = c.late.wrapping_add(n);
        }
        let after = last.wrapping_add(HIGH);
        // The tail (`idle_to`'s first pass; room is left for it).
        let tail = end.wrapping_sub(FIRST_EDGE).wrapping_sub(after);
        let long = (tail as i32) >= r.min_run as i32;
        if long && tail <= W_MAX.wrapping_add(RUN_IDLE) {
            io.push(m, r_word(tail.wrapping_sub(RUN_IDLE), level, 0));
            t.cursor = after.wrapping_add(tail);
            t.rise_hold = 0;
            t.dir_hold = 0;
            t.room = room.wrapping_sub(3);
        } else {
            t.cursor = after;
            t.rise_hold = r.min_period.saturating_sub(HIGH);
            t.dir_hold = r.dir_setup;
            t.room = room.wrapping_sub(2);
            if long {
                Self::idle_to(t, r, io, m, end);
            }
        }
        true
    }

    /// Any sample (module doc): runs of up to [`N_MAX`] steps, the rules
    /// applied (steps moved counted), runs without steps before a long gap,
    /// the tail.
    #[inline(never)]
    fn general<F: TxFifo>(
        &mut self,
        io: &mut F,
        m: usize,
        p: &Placed,
        level: bool,
        now: u32,
    ) -> bool {
        let (r, stats) = (Self::RULES, &mut self.counted);
        let Some(t) = self.tracks.get_mut(m) else {
            stats.lost = stats.lost.wrapping_add(p.n);
            return false;
        };
        Self::reanchor(t, stats, now);
        // The period within the program's field and the least period
        // (`min_period <= I_MAX + LOOP` by construction of `Rules`).
        let mut period = p.period;
        if p.n > 1 && !(r.min_period..=I_MAX.wrapping_add(LOOP)).contains(&period) {
            period = period.max(r.min_period).min(I_MAX.wrapping_add(LOOP));
            stats.moved = stats.moved.wrapping_add(p.n.wrapping_sub(1));
        }
        if p.n == 1 {
            period = r.min_period;
        }
        let mut left = p.n;
        let mut r1 = p.first;
        // At most ceil(2^15 / 31) runs; each pass writes or returns (and
        // the room allows at most four).
        for _ in 0..1100 {
            let k = left.min(N_MAX);
            let turn = level != t.level;
            let w_min = if turn {
                t.dir_hold.saturating_sub(DIR_AT)
            } else {
                0
            };
            // Least gap from the cursor to the first rising edge.
            let mut least = FIRST_EDGE.max(t.rise_hold);
            if turn {
                least = least.max(DIR_AT.max(t.dir_hold).wrapping_add(r.dir_setup));
            }
            if (r1.wrapping_sub(t.cursor) as i32) < least as i32 {
                r1 = t.cursor.wrapping_add(least);
                stats.moved = stats.moved.wrapping_add(k);
            }
            // A gap beyond W and S together: runs without steps first
            // (at the old DIR level), keeping R and P's room.
            for _ in 0..4 {
                let g = r1.wrapping_sub(t.cursor).wrapping_sub(FIRST_EDGE);
                if g <= W_MAX.wrapping_add(S_MAX) || t.room < 3 {
                    break;
                }
                let lv = t.level;
                Self::put(t, io, m, r_word(W_MAX, lv, 0));
                t.advance(W_MAX.wrapping_add(RUN_IDLE));
            }
            let g = r1.wrapping_sub(t.cursor).wrapping_sub(FIRST_EDGE);
            let w = w_min.max(g.saturating_sub(S_MAX));
            if t.room < 2 || w > W_MAX {
                stats.lost = stats.lost.wrapping_add(left);
                return false;
            }
            // `w <= g`: `g >= least - FIRST_EDGE`, and on a turn `least >=
            // dir_hold + dir_setup > w_min + FIRST_EDGE`; saturating keeps
            // `S` in its field if that relation were ever broken (the step
            // would then only come later).
            let s = g.saturating_sub(w);
            Self::put(t, io, m, r_word(w, level, k));
            Self::put(t, io, m, p_word(s, period.wrapping_sub(LOOP)));
            if turn {
                stats.dir_changes = stats.dir_changes.wrapping_add(1);
                t.level = level;
            }
            stats.steps = stats.steps.wrapping_add(k);
            let last = r1.wrapping_add(k.wrapping_sub(1).wrapping_mul(period));
            if last.wrapping_sub(p.end.wrapping_add(r.late_slack)) as i32 > 0 {
                stats.late = stats.late.wrapping_add(k);
            }
            t.cursor = last.wrapping_add(HIGH);
            t.rise_hold = r.min_period.saturating_sub(HIGH);
            t.dir_hold = r.dir_setup;
            left = left.wrapping_sub(k);
            if left == 0 {
                break;
            }
            r1 = last.wrapping_add(period);
        }
        Self::idle_to(t, r, io, m, p.end);
        left == 0
    }
}

#[cfg(test)]
#[path = "pio_run_tests.rs"]
mod tests;
