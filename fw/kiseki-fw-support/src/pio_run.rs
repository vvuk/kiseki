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
//! joined to 8 words (3.5.3, printed p. 323).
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
//! takes words meanwhile, so the count is never too high. It never writes
//! to a full FIFO. A FIFO can hold all 8 words after a tick with two
//! samples for a motor (catch-up); the room check is what keeps it there.
//!
//! **Queue.** A sample is written only when its FIFO has room for every
//! word it can need from the cursor as it stands (R and P per run of up
//! to [`N_MAX`] steps, runs without steps before a gap longer than `W`
//! and `S` together, one for the tail: 3 for a common sample). Otherwise
//! it waits in its motor's queue of [`QUEUE`] samples, in core 1's RAM,
//! and so does every later sample of that motor; nothing else is written
//! to that machine meanwhile (no fill). The first write to the motor in a
//! later tick (a new sample, or the tick's fill: [`Encoder::drain`])
//! writes the waiting samples first, in order, oldest first, as far as
//! the room read at that tick's start allows. A waiting sample is encoded when it is written, by
//! the same paths, from the cursor and the present cycle of that moment:
//! the pulse rules, the re-anchor and the late limit below hold for it
//! exactly as for a sample written at once, and its words are in no FIFO
//! until then, so they do not enter the dead-man's bound. A sample that
//! finds the queue full is not written: its steps are counted in
//! [`Counters::lost`] (the cursor stays), which latches `InternalError`
//! in `kiseki-fw-rp`. The halt counts the waiting samples' steps as not
//! emitted ([`Encoder::unplayed`]). A sample waits only while its FIFO
//! lacks room for its words: usually because the FIFO holds earlier
//! samples' runs (a common sample needs 3 words, so 6 or more are
//! queued), but a FIFO of moved runs without tails can hold only a few
//! microseconds of work per word. Why 4: a tick evaluates at most two
//! samples per motor (fw-core's catch-up: after a lost trigger, or once
//! for a stream that arrived less than the lead before its start), and the
//! machine frees about one sample's words per period, so the queue grows
//! by at most one sample per tick that catches up. It fills only while
//! ticks keep coming late and the stream's delay keeps growing; before
//! that the delay passes [`LATE_STOP_US`] and `kiseki-fw-rp` raises
//! `Late`, which stops motion ("Late runs"). On the event models (ticks up
//! to 700 us late, motion stopped at `Late`) the queue never overflowed;
//! if it did, the sample is counted lost, an `InternalError`.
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
//!
//! **Slips** (decision 4 of the design). A re-anchor made for a sample
//! with steps (a tick so late that the machine of a moving motor ran dry)
//! is a slip, counted in [`Counters::slips`]. The machine waited at its
//! `pull` from its cursor to the restarting store, and the stream's steps
//! from there on come that much later: a run is moved whole, keeping its
//! period (`moved`, and `late` past 2.5 us). So one slip delays the
//! stream by the stall's length (how late the tick was beyond the
//! machine's margin), plus the restart estimate's error, at most about
//! 0.6 us, which does not accumulate: every re-anchor is taken from the
//! device clock afresh. The delay is a time error of the motor against
//! the planned motion, and of one motor against another that did not
//! slip; positions are exact throughout. It is not shed at once: a moved
//! run starts at the earliest the rules allow after the previous one, so
//! each sample boundary takes back at most the step period less the least
//! period (2 us), shortening one step interval to as little as 2 us; at
//! 24 steps a tick that is about 2.2 us per window, so a 300 us delay
//! lasts about 14 ms of dense stream (400 us about 18 ms). A gap in the stream (a run without steps
//! longer than the delay) ends it at once. Slips that come faster than the
//! boundaries absorb them make the delay grow; past [`LATE_STOP_US`]
//! motion stops with `Late` ("Late runs"). An isolated slip stops nothing.
//!
//! **Late runs.** A run whose first step a rule holds back (a stall's
//! re-anchor, a late store, a stream that reached fw-core less than the
//! lead before its start, the least period) is moved whole and keeps its
//! period, so in a dense stream the delay carries into the following runs
//! ("Slips": shed at each sample boundary by up to the period less 2 us,
//! at once by a gap; counted [`Counters::moved`], and [`Counters::late`]
//! past 2.5 us). A run written with its last step more than
//! [`LATE_STOP_US`] (400 us) after its own window's end is overdue
//! ([`Counters::overdue`]): it is written, and `kiseki-fw-rp` raises
//! `Late` (`StopMotion`) for it, so fw-core hands over no further sample
//! and what was handed over plays (an ordinary stop: the reported position
//! stays exact). The largest delay of a legitimate case is about 300 us
//! (291 to 298 us on the event model: a stream reaching fw-core at its
//! very start, whose first runs wait behind the fill already written), so
//! the threshold leaves a period of margin for a store's latency or an
//! ordinary catch-up tick on top; a stream reaching fw-core more than
//! about 100 us after its start raises `Late`. So a step written without
//! `Late` is at most about [`LATE_STOP_US`] late against its plan (a step
//! before its run's end a little more, by its distance from that end):
//! the time error the host is not told about. The run that raises `Late`,
//! and waiting samples written after it, can be later against their own
//! windows than that, even more than [`LATE_LIMIT_US`]: their windows can
//! be older than the tick's newest by the queue's wait and fw-core's
//! catch-up lag (unbounded when fw-core lags across a gap in the stream,
//! where `burst` would play the same lag without a fault). What bounds
//! every run is the deadline: the encoder does not write a run whose last
//! step would come more than [`LATE_LIMIT_US`] (500 us) after the newest
//! window's end of the tick ([`Encoder::deadline`]: the scheduled time
//! plus the lead plus one period; before it is first set, each sample's
//! own window's end, which is never later): it is counted lost, which
//! latches `InternalError`. So no machine holds a rising edge later than
//! the newest window's end plus 500 us, 800 us after the last tick's
//! scheduled time (the dead-man's bound, `kiseki-fw-rp`'s `pio_step`). On
//! the event models, with ticks up to 700 us late and motion stopped at
//! `Late`, no run reached that limit.
//!
//! **Halt.** A lock-out or `Shutdown` fault drops the steps not yet
//! emitted and counts them exactly ([`Encoder::unplayed`]); no time or
//! timeline enters the count. The machines are stopped together by one
//! `CTRL` write (a disabled machine executes nothing further, 3.7, Table
//! 377, printed p. 356); after [`HALT_SETTLE`] cycles (the stop and the
//! last pin write through their register stages) the halt reads for each
//! `SMx_ADDR`, the TX FIFO level, the STEP level the PIO drives
//! (`DBG_PADOUT`) and Y (forced `mov isr, y` and `push` into the RX FIFO,
//! with STEP kept at its level).
//! The encoder keeps a tag per word written (R: steps and DIR level; P),
//! so the FIFO level says which run the machine was in and which words it
//! had not yet taken. Within the run: before address 10 no edge of it is
//! out; at 11 to 16 step `n - Y` has risen; at 10 it has risen exactly
//! when STEP is high. A rising edge is the step the driver sees, and the
//! PIO's STEP level shows deterministically whether it happened: a step
//! is counted emitted if and only if its rising edge left the machine.
//! The pulse is then held high [`HALT_HOLD`] cycles more (at least
//! [`HIGH`]) before STEP is driven low, so a step counted emitted is a
//! full pulse, never a runt.
//!
//! Y comes through the RX FIFO, which clearing `FJOIN_TX` gives back.
//! Unless the RX FIFO then holds exactly one word (`FLEVEL`), Y is not
//! read and the run in progress is counted unknown
//! ([`Unplayed::unknown`]), never guessed: empty, the `push` did not land;
//! more, a word was there before it. Nothing relies on that change of
//! `FJOIN_TX` flushing the FIFOs (the bench read the old TX level right
//! after it): the next arm empties every TX FIFO by [`FIFO`] forced
//! [`EXEC_PULL_NOBLOCK`] and arms only when they read back empty
//! ([`crate::pio_gate`]). The datasheet says a
//! forced instruction executes at once (3.5.7) but not what happens while
//! the machine's own delay counter runs (only in the high phase, 10 to
//! 13); on a part where it waits, the halt's closing `jmp 0 side 0` waits
//! too, so STEP stays high (a longer pulse, no further edge) and the
//! machine's program counter may stay in the high phase until the
//! restart. `kiseki-fw-rp` latches `InternalError` for an unknown count, a
//! lock-out until reset with the drivers released, which is what keeps
//! that case safe. The bench image's self-test found that the part executes
//! a forced instruction at once, also during a delay (no unknown count in
//! about 20 000 halts, stops at every address of the high phase), and that
//! `SMx_ADDR` shows the next instruction during a delay.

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
/// `mov isr, y side 0`: the halt's read of Y (3.4.8).
pub const EXEC_MOV_ISR_Y: u16 = 0xA0C2;
/// `push noblock side 0`: the ISR into the RX FIFO (3.4.6), which the
/// halt has given back its four words by clearing `FJOIN_TX`.
pub const EXEC_PUSH: u16 = 0x8000;
/// `pull noblock side 0`: the arm's drain of a stopped machine's TX FIFO,
/// one word per execution (3.4.7, printed p. 317: with the FIFO empty it
/// copies X into the OSR instead, which the program's `pull` at `top`
/// overwrites). Executed [`FIFO`] times it empties the FIFO whatever
/// changing `FJOIN_TX` did (the arm does not rely on that flush).
pub const EXEC_PULL_NOBLOCK: u16 = 0x8080;

/// The analyser mirror's whole program (`kiseki-fw-rp`'s `pio_step`, a
/// mirror image): `mov pins, pins` (3.4.8, Table 373: MOV `101`, no delay
/// or side-set, destination PINS `000`, operation none `00`, source PINS
/// `000`), alone between `wrap_bottom` and `wrap_top`. With `IN_BASE` the
/// mirrored STEP or DIR pin and `OUT_BASE` the mirror pin (`OUT_COUNT` 1),
/// a PIO1 state machine copies the pad to the mirror pin once per cycle,
/// whatever function drives the pad (the input is always connected:
/// 2.19.2, Table 281, printed p. 232), through the input synchroniser's 2
/// cycles (3.5.6.3, printed p. 330) and the output's register stage: the
/// mirror follows about 3 to 4 cycles (24 to 32 ns) late.
pub const MIRROR: u16 = 0xA000;

/// Where [`MIRROR`] sits in PIO1's instruction memory: the LED chain's
/// program is at 0 to 3, the bench images' pulse counter at 28 to 30.
pub const MIRROR_AT: u8 = 27;

/// `instr` with its side-set bit (STEP) set to `high`: the halt executes
/// its reads with STEP at the level the machine left, so that a forced
/// instruction never makes an edge (every instruction carries a side-set
/// value: `SIDESET_COUNT` 1 without the enable bit).
#[inline(always)]
pub const fn with_side(instr: u16, high: bool) -> u16 {
    (instr & !(1 << 12)) | (high as u16) << 12
}

// ------------------------------------------------------------ halt

/// What the exact halt reads from a stopped machine (all four are stopped
/// by one `CTRL` write first, so nothing moves while they are read).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stopped {
    /// `SMx_ADDR`: the instruction the machine executes next, or (during
    /// an instruction's delay cycles) that instruction or the next: both
    /// readings give the same count ([`Encoder::unplayed`]).
    pub addr: u8,
    /// Words in its TX FIFO (`FLEVEL`), read after the stop and before
    /// the FIFO is cleared.
    pub fifo: u32,
    /// Its Y register, read through the RX FIFO; `None` when the FIFO was
    /// empty after the forced `push` (`FSTAT.RXEMPTY`): then Y is not
    /// known, and neither is the count of the run in progress
    /// ([`Unplayed::unknown`]).
    pub y: Option<u32>,
    /// The STEP level the machine drives (`DBG_PADOUT`).
    pub step_high: bool,
}

/// Steps written to a machine and not emitted at a halt, by the DIR level
/// they were written with (the caller turns levels into signs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unplayed {
    /// Steps at DIR high.
    pub high: u32,
    /// Steps at DIR low.
    pub low: u32,
    /// Steps of the run in progress whose count needs Y and Y was not
    /// read ([`Stopped::y`] `None`): emitted or not is unknown, so they
    /// are in neither `high` nor `low`. Non-zero means the count is not
    /// trusted (`kiseki-fw-rp` latches `InternalError` for it).
    pub unknown: u32,
}

impl Unplayed {
    /// Both directions together.
    pub const fn total(&self) -> u32 {
        self.high.wrapping_add(self.low)
    }

    /// As motor steps: positive when DIR high means forward (`dir_low`
    /// false).
    pub const fn signed(&self, dir_low: bool) -> i32 {
        let d = (self.high as i32).wrapping_sub(self.low as i32);
        if dir_low { d.wrapping_neg() } else { d }
    }

    fn add(&mut self, tag: u8, n: u32) {
        if tag & TAG_HIGH != 0 {
            self.high = self.high.wrapping_add(n);
        } else {
            self.low = self.low.wrapping_add(n);
        }
    }
}

/// Words remembered per motor for the halt: the FIFO's 8, the run the
/// machine plays (R and P) and room to spare.
const HIST: usize = 16;
/// Tag of an R word (the others are P words, tag 0).
const TAG_R: u8 = 0x80;
/// R word at DIR high.
const TAG_HIGH: u8 = 0x40;

/// The tag of an R word with `n` steps at DIR `level`.
#[inline(always)]
const fn tag_r(level: bool, n: u32) -> u8 {
    TAG_R | (level as u8) << 6 | (n & N_MAX) as u8
}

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
/// The halt holds a pulse it caught high this many cycles more after its
/// reads, before STEP is driven low (`kiseki-fw-rp` waits it with
/// `cortex_m::asm::delay`, which waits at least the cycles it is given;
/// the host model waits exactly this). At least [`HIGH`]: the pulse rose
/// before the stop, so it is high at least `HIGH` cycles in all, never a
/// runt. The 8 over are margin, not needed by the argument.
pub const HALT_HOLD: u32 = HIGH + 8;
const _: () = assert!(HALT_HOLD >= HIGH);
/// The halt waits at least this many cycles (`kiseki-fw-rp`:
/// `cortex_m::asm::delay`) after its `CTRL` store before it reads
/// anything, so that the stop has taken effect and the last executed
/// instruction's pin write has passed the register stage between a state
/// machine and the pins (3.5.6.1, printed p. 330): `DBG_PADOUT` then shows
/// the level the stopped machine drives. This settle is what makes the
/// halt's reads of `FLEVEL` and `DBG_PADOUT` valid: on the SKR Pico a
/// PIO register read by the very next load after a store still shows the
/// value before it (the bench self-test: `DBG_PADOUT` after a forced
/// side-set on both edges, the RX level after a forced `push`, the TX
/// level after `FJOIN_TX` cleared), and after this settle the new one.
/// The datasheet gives no such latency. The halt waits it again after
/// each machine's forced `push`, before that machine's RX level read, so
/// that read is valid too; a level that is still not 1 after it (a `push`
/// that did not land, or a word there before) counts the run unknown, a
/// lock-out, never a wrong count.
pub const HALT_SETTLE: u32 = 8;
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
    late_stop: u32,
    late_limit: u32,
    min_run: u32,
}

/// A run whose last step would come more than this many microseconds
/// after the newest window's end ([`Encoder::deadline`]) is not written
/// (counted lost, which latches `InternalError`): the dead-man's bound in
/// `kiseki-fw-rp`'s `pio_step`, which this limit enforces against the
/// tick's newest window, not the run's own ([`Encoder`], "Late runs").
pub const LATE_LIMIT_US: u32 = 500;

/// A run written with its last step more than this many microseconds
/// after its sample's window ends is overdue ([`Counters::overdue`]):
/// `kiseki-fw-rp` raises `Late` (`StopMotion`) for it, so motion stops
/// through the ordinary path. This bounds what is written without
/// `Late`; the run that raises it can itself be later against its own
/// window, even past [`LATE_LIMIT_US`] (which counts from the newest
/// window). The run is written, so every step handed over is played and
/// the reported position stays exact ([`Encoder`], "Late runs").
pub const LATE_STOP_US: u32 = 400;
const _: () = assert!(LATE_STOP_US < LATE_LIMIT_US);

/// The `Late` fault's `detail` for overdue runs (`kiseki-fw-rp`): this
/// bit, and in the low 16 bits how late the last overdue run's last step
/// was past its window's end, in microseconds (saturated). The burst
/// output's `Late` for a sample above the step limit carries the step
/// count there instead, without this bit.
pub const LATE_DETAIL_OVERDUE: u32 = 1 << 31;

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
            late_stop: cpt.wrapping_mul(LATE_STOP_US),
            late_limit: cpt.wrapping_mul(LATE_LIMIT_US),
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

    /// A run whose last step is later than its window's end plus this is
    /// overdue ([`LATE_STOP_US`]).
    pub const fn late_stop(&self) -> u32 {
        self.late_stop
    }

    /// A run whose last step is later than the newest window's end plus
    /// this is not written ([`LATE_LIMIT_US`], [`Encoder::deadline`]).
    pub const fn late_limit(&self) -> u32 {
        self.late_limit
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

/// Samples that can wait per motor for FIFO room ([`Encoder`], "Queue").
pub const QUEUE: usize = 4;

/// A sample waiting for FIFO room: its steps in cycles and DIR level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Waiting {
    p: Placed,
    level: bool,
}

/// One motor's waiting samples, oldest first (a ring of [`QUEUE`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Queue {
    q: [Waiting; QUEUE],
    head: u8,
    len: u8,
}

impl Queue {
    const EMPTY: Waiting = Waiting {
        p: Placed {
            first: 0,
            period: 0,
            end: 0,
            n: 0,
        },
        level: false,
    };

    const fn new() -> Self {
        Self {
            q: [Self::EMPTY; QUEUE],
            head: 0,
            len: 0,
        }
    }

    #[inline(always)]
    fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline(always)]
    fn at(&self, k: u8) -> Waiting {
        let i = usize::from(self.head.wrapping_add(k)) % QUEUE;
        self.q.get(i).copied().unwrap_or(Self::EMPTY)
    }

    #[inline(always)]
    fn front(&self) -> Option<Waiting> {
        (self.len != 0).then(|| self.at(0))
    }

    /// `false` when full.
    fn push(&mut self, w: Waiting) -> bool {
        if usize::from(self.len) >= QUEUE {
            return false;
        }
        let i = usize::from(self.head.wrapping_add(self.len)) % QUEUE;
        if let Some(s) = self.q.get_mut(i) {
            *s = w;
        }
        self.len = self.len.wrapping_add(1);
        true
    }

    fn pop(&mut self) {
        if self.len != 0 {
            self.head = (self.head.wrapping_add(1)) % QUEUE as u8;
            self.len = self.len.wrapping_sub(1);
        }
    }
}

/// What [`Encoder::quick`] did with a sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Quick {
    /// Written by the straight path.
    Written,
    /// Re-anchored, no sample waiting; not for the straight path.
    Refused,
    /// Nothing done: a motor past `M`, no steps, or samples waiting.
    Other,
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
    /// Steps not written: the queue full, a run past the late limit
    /// ([`Encoder::deadline`]), no room left in the general path, or the
    /// output not armed.
    pub lost: u32,
    /// Stalled machines started again ([`REANCHOR`]), moving or not.
    pub rearms: u32,
    /// Slips: re-anchors made for a sample with steps (the machine ran
    /// dry while its motor moved, so the stream's following steps come
    /// later by the stall; decision 4 of the design: counted, motion
    /// goes on).
    pub slips: u32,
    /// Samples that waited for FIFO room ([`QUEUE`]).
    pub waited: u32,
    /// Most samples one motor had waiting.
    pub queue_max: u32,
    /// Runs written overdue: their last step more than
    /// [`Rules::late_stop`] after their window's end ([`LATE_STOP_US`];
    /// `kiseki-fw-rp` raises `Late` for them).
    pub overdue: u32,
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
    /// Words written since the arm (wrapping): the next word's tag goes to
    /// `tags[wr % HIST]`.
    wr: u8,
    /// Tags of the last [`HIST`] words written (`tag_r`, or 0 for P): the
    /// halt's record of what the machine holds.
    tags: [u8; HIST],
}

impl Track {
    const fn new() -> Self {
        Self {
            cursor: 0,
            rise_hold: 0,
            dir_hold: 0,
            room: 0,
            level: false,
            wr: 0,
            tags: [0; HIST],
        }
    }

    /// Record a written word's tag.
    #[inline(always)]
    fn rec(&mut self, tag: u8) {
        if let Some(s) = self.tags.get_mut(usize::from(self.wr) % HIST) {
            *s = tag;
        }
        self.wr = self.wr.wrapping_add(1);
    }

    /// The tag of the word written `back` words before the last one.
    #[inline(always)]
    fn tag_back(&self, back: u32) -> u8 {
        let i = u32::from(self.wr).wrapping_sub(1).wrapping_sub(back) as usize % HIST;
        self.tags.get(i).copied().unwrap_or(0)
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
    /// Per motor, samples waiting for FIFO room ("Queue").
    queues: [Queue; M],
    /// The last overdue run: its motor and how many cycles its last step
    /// came after its window's end ([`Encoder::overdue`]).
    overdue_at: (u8, u32),
    /// No run is written whose last step comes after this cycle: the
    /// newest window's end plus the late limit ([`Encoder::deadline`]);
    /// `None`: each sample's own window's end plus the limit.
    deadline: Option<u32>,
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
            late_stop: 0,
            late_limit: 0,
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
                slips: 0,
                waited: 0,
                queue_max: 0,
                overdue: 0,
                fifo_max: 0,
            },
            armed: false,
            queues: [Queue::new(); M],
            overdue_at: (0, 0),
            deadline: None,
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
        // A halt counted every waiting sample as unplayed (`unplayed`);
        // the gate arms only after a halt or from boot.
        self.queues = [Queue::new(); M];
        // A new cycle origin: the deadline is set again for it.
        self.deadline = None;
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

    /// The last overdue run ([`Counters::overdue`]): its motor and how many
    /// cycles its last step came after its window's end.
    pub fn overdue(&self) -> (u8, u32) {
        self.overdue_at
    }

    /// The tick's newest window ends at cycle `newest_end` (the scheduled
    /// time plus the lead plus one period): from now on no run is written
    /// whose last step would come more than [`LATE_LIMIT_US`] after it
    /// (module doc, "Late runs"). `kiseki-fw-rp` sets it at every tick's
    /// start, before any write. Until it is first set, the limit counts
    /// from each sample's own window's end, which is never later.
    #[inline(always)]
    pub fn deadline(&mut self, newest_end: u32) {
        self.deadline = Some(newest_end.wrapping_add(Self::RULES.late_limit));
    }

    /// [`Counters::steps`] as it stands (the bench lock-out's trigger,
    /// `pio_gate::Provoke`).
    #[inline(always)]
    pub fn written(&self) -> u32 {
        self.counted.steps
    }

    /// [`Counters::lost`] and [`Counters::overdue`] as they stand, without
    /// [`Encoder::stats`]'s fold of the FIFO levels (read every tick).
    #[inline(always)]
    pub fn lost_overdue(&self) -> (u32, u32) {
        (self.counted.lost, self.counted.overdue)
    }

    /// Motor `m`'s cursor (cycle of its next `pull`).
    pub fn cursor(&self, m: usize) -> Option<u32> {
        self.tracks.get(m).map(|t| t.cursor)
    }

    /// Words written to motor `m`'s FIFO since the arm (wrapping): the
    /// `since` of [`Encoder::mirror`].
    pub fn wr(&self, m: usize) -> u8 {
        self.tracks.get(m).map_or(0, |t| t.wr)
    }

    /// A joined motor group (`crate::pio_group`): `member`'s machine got
    /// every word written to `leader`'s since the leader's word count was
    /// `since` ([`Encoder::wr`]), the DIR level of each R word flipped
    /// when `flip`. Its track takes the leader's timeline, holds, room and
    /// DIR level (flipped), its record of the words those words' tags (the
    /// level flipped), and its queue the leader's waiting samples (the
    /// level flipped), so the exact halt counts the member's machine
    /// from its own record ([`Encoder::unplayed`]) and a split leaves the
    /// member's own state as its machine is.
    pub fn mirror(&mut self, leader: usize, member: usize, flip: bool, since: u8) {
        if leader == member {
            return;
        }
        let (Some(&lt), Some(&lq)) = (self.tracks.get(leader), self.queues.get(leader)) else {
            return;
        };
        let Some(mt) = self.tracks.get_mut(member) else {
            return;
        };
        let n = u32::from(lt.wr.wrapping_sub(since)).min(HIST as u32);
        for k in (0..n).rev() {
            let mut tag = lt.tag_back(k);
            if flip && tag & TAG_R != 0 {
                tag ^= TAG_HIGH;
            }
            mt.rec(tag);
        }
        mt.cursor = lt.cursor;
        mt.rise_hold = lt.rise_hold;
        mt.dir_hold = lt.dir_hold;
        mt.room = lt.room;
        mt.level = lt.level != flip;
        if let Some(mq) = self.queues.get_mut(member) {
            *mq = lq;
            for w in &mut mq.q {
                w.level = w.level != flip;
            }
        }
    }

    /// A joined group's room: the leader's FIFO room the least of its
    /// members' (`members`, bit per motor, the leader included), after
    /// [`Encoder::begin`]. The machines take the same words at the same
    /// cycles, so the levels differ by a word at most around a `pull`.
    pub fn group_room(&mut self, leader: usize, members: u8) {
        let mut room = FIFO;
        for (m, t) in self.tracks.iter().enumerate().take(8) {
            if members & (1u8 << m) != 0 {
                room = room.min(t.room);
            }
        }
        if let Some(t) = self.tracks.get_mut(leader) {
            t.room = room;
        }
    }

    /// The members of a group about to be joined (`members`, bit per
    /// motor, the leader its lowest) brought onto one timeline: each
    /// machine gets runs without steps up to the same cursor `T`, the last
    /// of them at the DIR level the group's words will give it (the
    /// leader's own level, a member's flipped where `flip` has its bit),
    /// so the group's first word finds every machine at the same `pull`
    /// and at its DIR level. `T` is the latest member's cursor plus
    /// [`Rules::min_run`] (and at least each member's DIR hold plus a run
    /// without steps), so every pad run is a valid run, a DIR change in
    /// it keeps its hold (the DIR point after the hold) and the next
    /// rising edge its setup (the members' holds afterwards at least
    /// [`Rules::dir_setup`]). A stalled machine is re-anchored first
    /// ("Stall": the timelines then agree to within the restart estimate,
    /// about 0.6 us). Afterwards the leader's track holds the latest
    /// holds and the least room of the members, and every member's track
    /// is the leader's ([`Encoder::mirror`]). `false` (nothing written;
    /// a stalled member may have been re-anchored, which the room check
    /// needs and its next write would do anyway) when a member has
    /// samples waiting or its FIFO lacks room for its pad: the join is
    /// refused `Busy`.
    pub fn align<F: TxFifo>(&mut self, io: &mut F, members: u8, flip: u8, now: u32) -> bool {
        let r = Self::RULES;
        let lead = members.trailing_zeros() as usize;
        let Some(level) = self.tracks.get(lead).map(|t| t.level) else {
            return false;
        };
        let each = |f: &mut dyn FnMut(usize)| {
            for m in 0..M.min(8) {
                if members & (1u8 << m) != 0 {
                    f(m);
                }
            }
        };
        let mut ok = true;
        each(&mut |m| ok &= !self.waiting(m));
        if !ok {
            return false;
        }
        // Re-anchor any stalled machine, then the target cycle as a
        // distance from the leader's cursor (every cursor within a few
        // milliseconds of it).
        let stats = &mut self.counted;
        let tracks = &mut self.tracks;
        each(&mut |m| {
            if let Some(t) = tracks.get_mut(m) {
                let _ = Self::reanchor(t, stats, now);
            }
        });
        let base = self.tracks.get(lead).map_or(0, |t| t.cursor);
        let mut target = 0i32;
        each(&mut |m| {
            if let Some(t) = self.tracks.get(m) {
                let pad = r.min_run.max(t.dir_hold.saturating_add(RUN_IDLE));
                let at = (t.cursor.wrapping_sub(base) as i32).saturating_add(pad as i32);
                target = target.max(at);
            }
        });
        let to = base.wrapping_add(target as u32);
        // Words per machine: runs of at most one word's length, the last
        // at least `min_run` long.
        let words = |gap: u32| -> u32 {
            let one = W_MAX.wrapping_add(RUN_IDLE);
            if gap <= one {
                1
            } else {
                gap.wrapping_sub(r.min_run).div_ceil(one).saturating_add(1)
            }
        };
        each(&mut |m| {
            if let Some(t) = self.tracks.get(m) {
                ok &= words(to.wrapping_sub(t.cursor)) <= t.room;
            }
        });
        if !ok {
            return false;
        }
        let (mut rise, mut hold, mut room) = (0u32, 0u32, FIFO);
        let tracks = &mut self.tracks;
        each(&mut |m| {
            let Some(t) = tracks.get_mut(m) else { return };
            let want = level != (flip & (1u8 << m) != 0 && m != lead);
            let one = W_MAX.wrapping_add(RUN_IDLE);
            let mut gap = to.wrapping_sub(t.cursor);
            while gap > one {
                let len = one.min(gap.wrapping_sub(r.min_run));
                let lv = t.level;
                Self::put(
                    t,
                    io,
                    m,
                    r_word(len.wrapping_sub(RUN_IDLE), lv, 0),
                    tag_r(lv, 0),
                );
                t.advance(len);
                gap = gap.wrapping_sub(len);
            }
            Self::put(
                t,
                io,
                m,
                r_word(gap.wrapping_sub(RUN_IDLE), want, 0),
                tag_r(want, 0),
            );
            t.advance(gap);
            if t.level != want {
                t.level = want;
                t.rise_hold = t.rise_hold.max(r.dir_setup);
            }
            rise = rise.max(t.rise_hold);
            hold = hold.max(t.dir_hold);
            room = room.min(t.room);
        });
        if let Some(t) = self.tracks.get_mut(lead) {
            t.rise_hold = rise;
            t.dir_hold = hold;
            t.room = room;
        }
        let since = self.wr(lead);
        for m in 0..M.min(8) {
            if members & (1u8 << m) != 0 && m != lead {
                self.mirror(lead, m, flip & (1u8 << m) != 0, since);
            }
        }
        true
    }

    /// Steps not written another way (the output not armed).
    pub fn not_written(&mut self, n: u32) {
        self.counted.lost = self.counted.lost.wrapping_add(n);
    }

    /// One word into motor `m`'s FIFO (room checked by the caller), with
    /// its tag for the halt.
    #[inline(always)]
    fn put<F: TxFifo>(t: &mut Track, io: &mut F, m: usize, word: u32, tag: u8) {
        io.push(m, word);
        t.rec(tag);
        t.room = t.room.wrapping_sub(1);
    }

    /// The exact halt's count for motor `m` (module doc, "Halt"): the
    /// steps written to its machine and not emitted, from what the stopped
    /// machine shows (`s`) and the record of the words written since the
    /// arm. Nothing for a motor past `M` or before the first arm.
    pub fn unplayed(&self, m: usize, s: &Stopped) -> Unplayed {
        let mut u = Unplayed::default();
        let Some(t) = self.tracks.get(m) else {
            return u;
        };
        if !self.armed {
            return u;
        }
        // Samples waiting for room were never written: none of their
        // steps has started.
        if let Some(q) = self.queues.get(m) {
            for k in 0..q.len {
                let w = q.at(k);
                if w.level {
                    u.high = u.high.wrapping_add(w.p.n);
                } else {
                    u.low = u.low.wrapping_add(w.p.n);
                }
            }
        }
        // The FIFO holds the last `fifo` words written: none of their
        // steps has started.
        let fifo = s.fifo.min(FIFO);
        for k in 0..fifo {
            let tag = t.tag_back(k);
            if tag & TAG_R != 0 {
                u.add(tag, u32::from(tag) & N_MAX);
            }
        }
        // The run the machine is in: its R is the last word pulled (after
        // `top`, up to the pull of P) or the one before it (after the pull
        // of P). At `top` (0) the last run has ended: every edge of it
        // was emitted, the last one's high phase too.
        let back = match s.addr {
            1..=PULL_P => fifo,
            8..=WRAP_TOP => fifo.wrapping_add(1),
            _ => return u,
        };
        let tag = t.tag_back(back);
        if tag & TAG_R == 0 {
            return u;
        }
        let n = u32::from(tag) & N_MAX;
        // In the step loop Y counts the steps after the present one: Y =
        // n - 1 - k during step k (0-based) up to `jmp y--` at 16. Step k
        // is emitted once its rising edge (the side-set of 10) is out:
        // at 11 to 16 always, at 10 exactly when STEP is high (the pin
        // shows whether 10 has executed, whichever address a delay
        // shows). Before 10 nothing of the run is emitted.
        let left = match (s.addr, s.y) {
            (1..=9, _) => n,
            // Y not read: the run's count is unknown (the FIFO's words
            // above are still exact).
            (_, None) => {
                u.unknown = n;
                return u;
            }
            (10, Some(y)) => y.saturating_add(1).saturating_sub(u32::from(s.step_high)),
            (_, Some(y)) => y,
        };
        u.add(tag, left.min(n));
        u
    }

    /// A cursor at or before `now` (the present cycle): the machine may be
    /// stalled at its `pull`; it starts on the next word. The cursor moves
    /// to where the restart is expected ([`REANCHOR`]). The holds stay as
    /// they are: they count from the machine's pull, which comes no
    /// earlier than the end of its last run, so they hold whenever the
    /// pull really happens (module doc, "Stall").
    #[inline(always)]
    fn reanchor(t: &mut Track, stats: &mut Counters, now: u32) -> bool {
        if now.wrapping_sub(t.cursor) as i32 >= 0 {
            t.cursor = now.wrapping_add(REANCHOR);
            stats.rearms = stats.rearms.wrapping_add(1);
            return true;
        }
        false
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
            Self::put(
                t,
                io,
                m,
                r_word(len.wrapping_sub(RUN_IDLE), level, 0),
                tag_r(level, 0),
            );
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
        // Samples waiting: written first if they fit; while any waits,
        // no run without steps goes ahead of it ("Queue").
        if self.waiting(m) {
            self.drain(io, m, now);
            if self.waiting(m) {
                return;
            }
        }
        let Some(t) = self.tracks.get_mut(m) else {
            return;
        };
        let _ = Self::reanchor(t, &mut self.counted, now);
        let (cursor, room) = (t.cursor, t.room);
        let gap = to.wrapping_sub(FIRST_EDGE).wrapping_sub(cursor);
        if (gap as i32) < r.min_run as i32 || room == 0 {
            return;
        }
        if gap <= W_MAX.wrapping_add(RUN_IDLE) {
            // `idle_to`'s one pass: the run uses up both holds (`min_run`
            // is above them).
            io.push(m, r_word(gap.wrapping_sub(RUN_IDLE), t.level, 0));
            t.rec(tag_r(t.level, 0));
            t.cursor = cursor.wrapping_add(gap);
            t.rise_hold = 0;
            t.dir_hold = 0;
            t.room = room.wrapping_sub(1);
            return;
        }
        self.fill_long(io, m, to);
    }

    /// The tick's end: [`Encoder::fill`] for each motor in `mask` (bit
    /// `m`), in order, up to `to[m]`, `now()` giving the present cycle
    /// right before its own fill. One call, the tracks register-relative.
    #[inline(never)]
    pub fn fill_each<F: TxFifo>(
        &mut self,
        io: &mut F,
        mask: u8,
        to: &[u32; M],
        now: impl Fn() -> u32,
    ) {
        // Opaque, as in `straight`: fields at small offsets.
        let this = core::hint::black_box(self);
        for (m, &to) in to.iter().enumerate() {
            if u32::from(mask).checked_shr(m as u32).unwrap_or(0) & 1 != 0 {
                this.fill(io, m, to, now());
            }
        }
    }

    /// The cycle a tick's end fills a motor's machine up to (given to
    /// [`Encoder::fill`]), the newest window being `due` to `due_idle`
    /// (its start and end):
    ///
    /// * `next` (fw-core's `next_sample`: `Some` from the moment its
    ///   stream's start is taken in, also while the start is ahead): that
    ///   instant less one DIR setup, so a step due at that window's very
    ///   start keeps its time even when it turns the direction (the DIR
    ///   point [`DIR_AT`] after its run's pull, the setup after that);
    ///   samples without steps are not handed over, so a slow motor keeps
    ///   the whole margin. Never past `due_idle`: a stream queued for later
    ///   (its `next` its start, any distance ahead) is filled as far as a
    ///   motor without one, so no machine holds runs past the newest
    ///   window's end (the dead-man's bound, module doc of `kiseki-fw-rp`'s
    ///   `pio_step`).
    /// * no `next` but `busy` (segments in its ring not yet taken in):
    ///   `due`, as the stream's start is the host's time.
    /// * neither: `due_idle`; its next stream reaches fw-core through a
    ///   later tick's intake.
    ///
    /// All comparisons wrap (the cycle count's origin is the arm). A queued
    /// start more than 2^31 cycles (17 s) ahead therefore compares as
    /// behind `due_idle` and is returned as it is; [`Encoder::fill`] then
    /// sees a negative gap and writes nothing, so the machine runs dry and
    /// is re-anchored at the next tick (counted in [`Counters::rearms`]):
    /// it under-fills, never over-fills.
    #[inline(always)]
    pub const fn horizon(next: Option<u32>, busy: bool, due: u32, due_idle: u32) -> u32 {
        match next {
            Some(t) => {
                let to = t.wrapping_sub(Self::RULES.dir_setup);
                if (due_idle.wrapping_sub(to) as i32) < 0 {
                    due_idle
                } else {
                    to
                }
            }
            None if busy => due,
            None => due_idle,
        }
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
        if fast {
            match self.quick(io, m, p, level, now) {
                Quick::Written => return true,
                // Re-anchored, nothing waiting, not straight: the rest of
                // the way below, without trying the straight path again.
                Quick::Refused => return self.settle(io, m, p, level, now, false),
                Quick::Other => {}
            }
        }
        self.sample_slow(io, m, p, level, now, fast)
    }

    /// The common sample in one call (the motion tick's hot path): a motor
    /// with no sample waiting, re-anchored, then the straight path.
    /// [`Quick::Other`] (a motor past `M`, no steps, or samples waiting)
    /// before anything is changed; [`Quick::Refused`] after the re-anchor
    /// when the straight path does not take it (it writes nothing then).
    /// Its taking the sample implies what [`Encoder::settle`]'s queue
    /// check asks (no sample waiting, `need` = 3, room for three words),
    /// so the result is exactly [`Encoder::sample_slow`]'s.
    #[inline(never)]
    fn quick<F: TxFifo>(
        &mut self,
        io: &mut F,
        m: usize,
        p: &Placed,
        level: bool,
        now: u32,
    ) -> Quick {
        // Opaque, as in `straight`: fields at small offsets.
        let this = core::hint::black_box(self);
        let waiting = this.queues.get(m).is_none_or(|q| !q.is_empty());
        if waiting || p.n == 0 {
            return Quick::Other;
        }
        let Some(t) = this.tracks.get_mut(m) else {
            return Quick::Other;
        };
        let c = &mut this.counted;
        if Self::reanchor(t, c, now) {
            c.slips = c.slips.wrapping_add(1);
        }
        if Self::straight_in(t, c, io, m, p, level) {
            Quick::Written
        } else {
            Quick::Refused
        }
    }

    /// [`Encoder::sample`] the long way (the tests' reference with `fast`
    /// false): the waiting samples first, then [`Encoder::settle`].
    #[inline(never)]
    fn sample_slow<F: TxFifo>(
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
        if self.waiting(m) {
            self.drain(io, m, now);
        }
        self.settle(io, m, p, level, now, fast)
    }

    /// A sample of motor `m < M` with steps, the waiting samples written
    /// as far as they fit: re-anchor, then it waits or is encoded.
    #[inline(never)]
    fn settle<F: TxFifo>(
        &mut self,
        io: &mut F,
        m: usize,
        p: &Placed,
        level: bool,
        now: u32,
        fast: bool,
    ) -> bool {
        let (Some(t), Some(q)) = (self.tracks.get_mut(m), self.queues.get_mut(m)) else {
            return false;
        };
        if Self::reanchor(t, &mut self.counted, now) {
            self.counted.slips = self.counted.slips.wrapping_add(1);
        }
        // Behind samples already waiting, or without room for all its
        // words: it waits ("Queue"); with the queue full it is lost.
        if !q.is_empty() || t.room < Self::need(t, p) {
            if !q.push(Waiting { p: *p, level }) {
                self.counted.lost = self.counted.lost.wrapping_add(p.n);
                return false;
            }
            let c = &mut self.counted;
            c.waited = c.waited.wrapping_add(1);
            c.queue_max = c.queue_max.max(u32::from(q.len));
            return true;
        }
        self.encode(io, m, p, level, now, fast)
    }

    /// Words a sample needs at most from the cursor as it stands: per run
    /// of up to [`N_MAX`] steps R and P, before a gap longer than `W` and
    /// `S` together the runs without steps that cover it, and one for the
    /// tail.
    #[inline(always)]
    fn need(t: &Track, p: &Placed) -> u32 {
        if p.n <= N_MAX {
            let g = p.first.wrapping_sub(t.cursor).wrapping_sub(FIRST_EDGE);
            if (g as i32) <= W_MAX.wrapping_add(S_MAX) as i32 {
                return 3;
            }
        }
        Self::need_long(t, p)
    }

    /// [`Encoder::need`] beyond one run or one word's gap.
    #[inline(never)]
    fn need_long(t: &Track, p: &Placed) -> u32 {
        let mut runs = 0u32;
        let mut left = p.n;
        while left > 0 && runs < 1100 {
            left = left.saturating_sub(N_MAX);
            runs = runs.wrapping_add(1);
        }
        let mut g = p.first.wrapping_sub(t.cursor).wrapping_sub(FIRST_EDGE);
        let mut gap = 0u32;
        while (g as i32) > W_MAX.wrapping_add(S_MAX) as i32 && gap < 4 {
            g = g.wrapping_sub(W_MAX.wrapping_add(RUN_IDLE));
            gap = gap.wrapping_add(1);
        }
        runs.saturating_mul(2).saturating_add(gap).saturating_add(1)
    }

    /// Samples waiting for motor `m` (its machine's runs are written only
    /// after theirs).
    #[inline(always)]
    pub fn waiting(&self, m: usize) -> bool {
        self.queues.get(m).is_some_and(|q| !q.is_empty())
    }

    /// Motor `m`'s waiting samples written in order as far as the FIFO
    /// has room for each one's words (`now` the present cycle); the first
    /// that does not fit, and every one after it, waits for the next tick.
    /// [`Encoder::sample`] and [`Encoder::fill`] call it first, so the
    /// first write to a motor in a tick (a new sample or the tick's fill)
    /// writes its waiting samples before anything else.
    pub fn drain<F: TxFifo>(&mut self, io: &mut F, m: usize, now: u32) {
        for _ in 0..QUEUE {
            let (Some(t), Some(q)) = (self.tracks.get_mut(m), self.queues.get_mut(m)) else {
                return;
            };
            let Some(w) = q.front() else {
                return;
            };
            if Self::reanchor(t, &mut self.counted, now) {
                self.counted.slips = self.counted.slips.wrapping_add(1);
            }
            if t.room < Self::need(t, &w.p) {
                return;
            }
            q.pop();
            self.encode(io, m, &w.p, w.level, now, true);
        }
    }

    /// A sample's words (the queue settled): the straight path, or the
    /// general one.
    #[inline(always)]
    fn encode<F: TxFifo>(
        &mut self,
        io: &mut F,
        m: usize,
        p: &Placed,
        level: bool,
        now: u32,
        fast: bool,
    ) -> bool {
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
    /// for any other sample it writes nothing and returns `false`. Its
    /// callers re-anchor first (the general path's own re-anchor then
    /// changes nothing). Out of line, as the general path:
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
        // Opaque: the encoder is a static, whose address the compiler
        // would otherwise fold into every field's address (a literal load
        // each); through a register, the fields are small offsets.
        let this = core::hint::black_box(self);
        let Some(t) = this.tracks.get_mut(m) else {
            return false;
        };
        // No re-anchor here: its callers ([`Encoder::settle`],
        // [`Encoder::drain`]) made it right before, with this `now`, so a
        // second one would find the cursor ahead and change nothing.
        let _ = now;
        Self::straight_in(t, &mut this.counted, io, m, p, level)
    }

    /// [`Encoder::straight`]'s body on motor `m`'s track `t` and the
    /// counters `c` (also [`Encoder::quick`]'s).
    #[inline(always)]
    fn straight_in<F: TxFifo>(
        t: &mut Track,
        c: &mut Counters,
        io: &mut F,
        m: usize,
        p: &Placed,
        level: bool,
    ) -> bool {
        let r = Self::RULES;
        // A tail of at least `min_run` uses up both holds.
        const {
            assert!(
                Self::RULES.min_run >= Self::RULES.min_period.saturating_sub(HIGH)
                    && Self::RULES.min_run >= Self::RULES.dir_setup
            )
        };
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
        let last = first.wrapping_add(n.wrapping_sub(1).wrapping_mul(period));
        let end = p.end;
        // A run past the Late threshold is the general path's, which
        // counts it overdue or refuses it (never so for a sample the
        // filler made: its steps lie in its window, and this path moves
        // none).
        if last.wrapping_sub(end.wrapping_add(r.late_stop)) as i32 > 0 {
            return false;
        }
        io.push(m, r_word(0, level, n));
        io.push(
            m,
            p_word(g.wrapping_sub(FIRST_EDGE), period.wrapping_sub(LOOP)),
        );
        t.rec(tag_r(level, n));
        t.rec(0);
        c.steps = c.steps.wrapping_add(n);
        if last.wrapping_sub(end.wrapping_add(r.late_slack)) as i32 > 0 {
            c.late = c.late.wrapping_add(n);
        }
        let after = last.wrapping_add(HIGH);
        // The tail (`idle_to`'s first pass; room is left for it).
        let tail = end.wrapping_sub(FIRST_EDGE).wrapping_sub(after);
        let long = (tail as i32) >= r.min_run as i32;
        if long && tail <= W_MAX.wrapping_add(RUN_IDLE) {
            io.push(m, r_word(tail.wrapping_sub(RUN_IDLE), level, 0));
            t.rec(tag_r(level, 0));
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
        let _ = Self::reanchor(t, stats, now);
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
                Self::put(t, io, m, r_word(W_MAX, lv, 0), tag_r(lv, 0));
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
            let last = r1.wrapping_add(k.wrapping_sub(1).wrapping_mul(period));
            // A delay carried this far (module doc, "Late runs"): not
            // written, so no machine holds work past the bound.
            let past = last.wrapping_sub(p.end);
            let limit = self.deadline.unwrap_or(p.end.wrapping_add(r.late_limit));
            if last.wrapping_sub(limit) as i32 > 0 {
                stats.lost = stats.lost.wrapping_add(left);
                return false;
            }
            // Written, and `Late` raised for it (motion stops through the
            // ordinary path): this bounds what is written without `Late`;
            // this run itself can be later against its own window, even
            // past the limit, which counts from the newest window (module
            // doc, "Late runs").
            if past.wrapping_sub(r.late_stop) as i32 > 0 {
                stats.overdue = stats.overdue.wrapping_add(1);
                self.overdue_at = (m as u8, past);
            }
            Self::put(t, io, m, r_word(w, level, k), tag_r(level, k));
            Self::put(t, io, m, p_word(s, period.wrapping_sub(LOOP)), 0);
            if turn {
                stats.dir_changes = stats.dir_changes.wrapping_add(1);
                t.level = level;
            }
            stats.steps = stats.steps.wrapping_add(k);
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

// ------------------------------------------------------------ self-test

/// The plan of the bench image's halt self-test (`kiseki-fw-rp`'s
/// `pio_halt_test`, check 3), shared with the host test that shows what
/// it covers (`halt_sweep_covers_every_address_and_phase`).
///
/// Per combination (the first sample's steps 1 to 25, both DIR levels;
/// [`combo`]) the encoder writes two samples to motor 0's machine
/// ([`write`]), the machine starts, and the real halt stops it after a
/// wait; once per offset `o` ([`offsets`]: from [`first`] to past the
/// run's end, [`STRIDE`] cycles apart). The wait is `cortex_m::asm::delay`,
/// 3 cycles per count on the M0+, so an offset is a count `q` and a shift
/// `r` of 0 to 2 cycles of the samples themselves ([`wait`]: `3q - r =
/// o`): the stop falls `o` cycles (plus a constant: the code between the
/// enable and the halt's stop) into the run, to the cycle. `STRIDE` is
/// prime and shares no factor with the program's cycles (64 high, 16 per
/// delayed instruction, 67 per loop) or the samples' periods (300 and
/// 280), and the first offset turns with the combination, so across the
/// sweep every address, every cycle of a pulse and every cycle around
/// each edge of both samples is a stop.
pub mod sweep {
    use super::{Encoder, Placed, TxFifo};

    /// Cycles between two stops of one combination.
    pub const STRIDE: u32 = 11;
    /// Combinations: 25 step counts, two DIR levels.
    pub const COMBOS: u32 = 50;

    /// Combination `c`'s first sample: steps and DIR level.
    pub const fn combo(c: u32) -> (u32, bool) {
        ((c / 2).wrapping_add(1), c % 2 == 1)
    }

    /// Combination `c`'s first offset (`c` mod [`STRIDE`]).
    pub const fn first(c: u32) -> u32 {
        c % STRIDE
    }

    /// Offset `o` as the wait's count `q` and the samples' shift `r`
    /// (`3q - r = o`, `r` 0 to 2).
    pub const fn wait(o: u32) -> (u32, u32) {
        let q = o.saturating_add(2) / 3;
        (q, q.wrapping_mul(3).wrapping_sub(o))
    }

    /// The offsets of combination `c` for a run whose machine stalls at
    /// `top` from cycle `end` on: up to a stride past it.
    pub fn offsets(c: u32, end: u32) -> impl Iterator<Item = u32> {
        (first(c)..=end.saturating_add(STRIDE)).step_by(STRIDE as usize)
    }

    /// Combination `c`'s two samples, shifted `r` cycles, into motor `m`'s
    /// machine (the encoder just armed, the FIFO empty): `n` steps 300
    /// cycles apart from cycle 300, then `1 + n % 5` steps 280 apart, 400
    /// cycles after the first sample's runs, the other direction when `n`
    /// is even. `Some((steps, end))`, `end` the cycle the machine pulls
    /// again (stalls); `None` if the encoder refused them.
    pub fn write<F: TxFifo, const M: usize, const CPT: u32>(
        enc: &mut Encoder<M, CPT>,
        io: &mut F,
        m: usize,
        c: u32,
        r: u32,
    ) -> Option<(u32, u32)> {
        let (n, level) = combo(c);
        // Before the cursor, so no re-anchor moves it.
        let now = 0u32.wrapping_sub(1_000);
        let a = 300u32.wrapping_add(r);
        let one = Placed {
            first: a,
            period: 300,
            end: a.wrapping_add(n.wrapping_mul(300)),
            n,
        };
        if !enc.sample(io, m, &one, level, now) {
            return None;
        }
        let b = enc.cursor(m)?.wrapping_add(400);
        let n2 = (n % 5).wrapping_add(1);
        let two = Placed {
            first: b,
            period: 280,
            end: b.wrapping_add(n2.wrapping_mul(280)),
            n: n2,
        };
        if !enc.sample(io, m, &two, level != (n % 2 == 0), now) {
            return None;
        }
        Some((n.wrapping_add(n2), enc.cursor(m)?))
    }
}

#[cfg(test)]
#[path = "pio_run_tests.rs"]
mod tests;
