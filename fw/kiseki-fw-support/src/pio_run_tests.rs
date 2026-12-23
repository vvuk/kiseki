// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host tests of the run-word step output: an interpreter of one PIO block
//! as the RP2040 datasheet (chapter 3) describes it runs [`PROGRAM`]'s
//! words themselves (a wrong encoding, delay, side-set bit or bit order
//! fails here, not only a wrong intent), fed by the [`Encoder`] from a
//! simulated motion tick; the edges it produces are checked against the
//! encoder's own placement, the ideal step times and the pulse rules.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

use super::*;
use crate::step_interval::{Chord, Filler, LEAD_TICKS};
use kiseki_motion_eval::{Evaluator, FRAC_BITS, Prepared};
extern crate std;
use std::collections::VecDeque;
use std::vec::Vec;

// ------------------------------------------------------------ interpreter

/// One state machine's configuration (the registers that matter here).
#[derive(Clone, Copy, Debug)]
struct Cfg {
    /// `IN_BASE` (only `mov` from PINS reads it here).
    in_base: u8,
    sideset_base: u8,
    sideset_count: u8,
    out_base: u8,
    out_count: u8,
    set_base: u8,
    set_count: u8,
    wrap_bottom: u8,
    wrap_top: u8,
}

#[derive(Clone, Debug)]
struct Sm {
    cfg: Cfg,
    pc: u8,
    osr: u32,
    /// Output shift count (bits shifted out since the last pull).
    shift: u32,
    x: u32,
    y: u32,
    delay: u32,
    /// The instruction whose delay cycles run (what `SMx_ADDR` may show
    /// during them, [`Pio::addr`]).
    cur: u8,
    isr: u32,
    /// RX FIFO (four words: the halt clears `FJOIN_TX` before it pushes).
    rx: VecDeque<u32>,
    enabled: bool,
    fifo: VecDeque<u32>,
    txstall: bool,
    txover: bool,
    /// Cycles at which a `pull` took a word.
    pulls: Vec<(u64, u8)>,
    /// Cycle at which it stalled at a `pull` and still waits.
    stalled_at: Option<u64>,
}

/// One PIO block: shared instruction memory, the state machines, the
/// pins it drives (levels and directions) and a log of every pin change.
#[derive(Clone)]
struct Pio {
    /// `SMx_ADDR` during an instruction's delay shows that instruction
    /// (`true`) or the next one (`false`): the datasheet does not say, and
    /// the halt's count must hold either way.
    addr_shows_current: bool,
    /// A forced instruction (`SMx_INSTR`) on a machine whose delay
    /// counter still runs does nothing (`true`), or executes at once
    /// (`false`, the datasheet's reading): 3.5.7 does not cover the case,
    /// so the halt must at least see it (an empty RX FIFO).
    forced_waits_for_delay: bool,
    /// Changing `FJOIN_TX` empties both FIFOs (`true`, the datasheet's
    /// reading, 3.5.3) or leaves their words (`false`: the bench read TX 3
    /// right after clearing it; the arm drains explicitly, so nothing may
    /// depend on the flush).
    join_flushes: bool,
    /// The halt waits [`HALT_SETTLE`] after each machine's forced `push`
    /// before it reads the RX level (`true`, as `kiseki-fw-rp` does), or
    /// reads it by the very next load (`false`). On the part such a read
    /// shows the level from before the store (the bench self-test: 0
    /// after a `push`); the model gives it so: a read without the settle
    /// sees the RX FIFO as it was before the `push`.
    rx_settle: bool,
    mem: [u16; 32],
    sm: Vec<Sm>,
    pins: u32,
    dirs: u32,
    cycle: u64,
    /// (cycle, gpio, level) of every change of a pin's level.
    edges: Vec<(u64, u8, bool)>,
}

enum Done {
    Stall,
    Next(Option<u8>),
}

impl Pio {
    fn new(cfgs: &[Cfg]) -> Self {
        let mut mem = [0u16; 32];
        mem[..PROGRAM.len()].copy_from_slice(&PROGRAM);
        Self {
            addr_shows_current: false,
            forced_waits_for_delay: false,
            rx_settle: true,
            join_flushes: true,
            mem,
            sm: cfgs
                .iter()
                .map(|c| Sm {
                    cfg: *c,
                    pc: 0,
                    osr: 0,
                    shift: 32,
                    x: 0,
                    y: 0,
                    delay: 0,
                    cur: 0,
                    isr: 0,
                    rx: VecDeque::new(),
                    enabled: false,
                    fifo: VecDeque::new(),
                    txstall: false,
                    txover: false,
                    pulls: Vec::new(),
                    stalled_at: None,
                })
                .collect(),
            pins: 0,
            dirs: 0,
            cycle: 0,
            edges: Vec::new(),
        }
    }

    fn write_pins(&mut self, base: u8, count: u8, data: u32) {
        for i in 0..count {
            let g = (base + i) % 32;
            let v = data >> i & 1 != 0;
            if (self.pins >> g & 1 != 0) != v {
                self.pins ^= 1 << g;
                self.edges.push((self.cycle, g, v));
            }
        }
    }

    fn write_dirs(&mut self, base: u8, count: u8, data: u32) {
        for i in 0..count {
            let g = (base + i) % 32;
            self.dirs = (self.dirs & !(1 << g)) | (data >> i & 1) << g;
        }
    }

    /// Execute `instr` on machine `k` (3.4). Side-set first: it takes
    /// effect even when the instruction stalls (3.2.4).
    fn execute(&mut self, k: usize, instr: u16, forced: bool) -> Done {
        let c = self.sm[k].cfg;
        assert!(c.sideset_count <= 5);
        let field = u32::from(instr >> 8 & 31);
        let delay_bits = 5 - u32::from(c.sideset_count);
        if c.sideset_count > 0 {
            let side = field >> delay_bits;
            self.write_pins(c.sideset_base, c.sideset_count, side);
        }
        let delay = field & ((1 << delay_bits) - 1);
        let op = instr >> 13;
        let arg = u32::from(instr & 0xFF);
        let mut jump = None;
        match op {
            0 => {
                let s = &mut self.sm[k];
                let taken = match arg >> 5 {
                    0 => true,
                    1 => s.x == 0,
                    2 => {
                        let t = s.x != 0;
                        s.x = s.x.wrapping_sub(1);
                        t
                    }
                    3 => s.y == 0,
                    4 => {
                        let t = s.y != 0;
                        s.y = s.y.wrapping_sub(1);
                        t
                    }
                    5 => s.x != s.y,
                    cond => panic!("jmp condition {cond} not modelled"),
                };
                if taken {
                    jump = Some((arg & 31) as u8);
                }
            }
            3 => {
                let n = match arg & 31 {
                    0 => 32,
                    b => b,
                };
                let s = &mut self.sm[k];
                // Shift right: the least significant bits go out.
                let data = if n == 32 {
                    s.osr
                } else {
                    s.osr & ((1 << n) - 1)
                };
                s.osr = if n == 32 { 0 } else { s.osr >> n };
                s.shift = (s.shift + n).min(32);
                match arg >> 5 {
                    0 => self.write_pins(c.out_base, c.out_count, data),
                    1 => s.x = data,
                    2 => s.y = data,
                    3 => {}
                    4 => self.write_dirs(c.out_base, c.out_count, data),
                    5 => jump = Some(data as u8 & 31),
                    d => panic!("out destination {d} not modelled"),
                }
            }
            4 if arg & 0x80 == 0 => {
                // push (3.4.6): noblock only; a full RX FIFO drops it.
                assert!(arg & 0x60 == 0, "push iffull or block not modelled");
                let s = &mut self.sm[k];
                if s.rx.len() < 4 {
                    s.rx.push_back(s.isr);
                }
                s.isr = 0;
            }
            4 => {
                assert!(arg & 0x40 == 0, "pull ifempty not modelled");
                let block = arg & 0x20 != 0;
                let cycle = self.cycle;
                let s = &mut self.sm[k];
                if let Some(w) = s.fifo.pop_front() {
                    s.osr = w;
                    s.shift = 0;
                    s.pulls.push((cycle, s.pc));
                    s.stalled_at = None;
                } else if block {
                    s.txstall = true;
                    s.stalled_at.get_or_insert(cycle);
                    return Done::Stall;
                } else {
                    s.osr = s.x;
                    s.shift = 0;
                }
            }
            5 => {
                assert_eq!(arg >> 3 & 3, 0, "mov operation not modelled");
                let s = &mut self.sm[k];
                let v = match arg & 7 {
                    // PINS: the levels from `IN_BASE` up (the input
                    // synchroniser's delay not modelled).
                    0 => self.pins.rotate_right(u32::from(c.in_base)),
                    1 => s.x,
                    2 => s.y,
                    3 => 0,
                    7 => s.osr,
                    src => panic!("mov source {src} not modelled"),
                };
                match arg >> 5 {
                    1 => s.x = v,
                    2 => s.y = v,
                    7 => {
                        s.osr = v;
                        s.shift = 0;
                    }
                    6 => s.isr = v,
                    0 => self.write_pins(c.out_base, c.out_count, v),
                    d => panic!("mov destination {d} not modelled"),
                }
            }
            7 => {
                let data = arg & 31;
                match arg >> 5 {
                    0 => self.write_pins(c.set_base, c.set_count, data),
                    1 => self.sm[k].x = data,
                    2 => self.sm[k].y = data,
                    4 => self.write_dirs(c.set_base, c.set_count, data),
                    d => panic!("set destination {d} not modelled"),
                }
            }
            o => panic!("opcode {o} not modelled"),
        }
        // Delay cycles follow the instruction (a jmp's too, 3.4.2);
        // ignored on an instruction written to SMx_INSTR (3.5.7).
        if !forced {
            self.sm[k].delay = delay;
        }
        Done::Next(jump)
    }

    /// SMx_INSTR: executed at once, also while disabled; the program
    /// counter moves only if the instruction jumps (3.5.7).
    fn exec(&mut self, k: usize, instr: u16) {
        if self.forced_waits_for_delay && self.sm[k].delay > 0 {
            return;
        }
        match self.execute(k, instr, true) {
            Done::Next(Some(t)) => self.sm[k].pc = t,
            Done::Next(None) => {}
            Done::Stall => panic!("a forced instruction stalled"),
        }
    }

    /// One system cycle (clock divider 1) of every enabled machine.
    fn step(&mut self) {
        for k in 0..self.sm.len() {
            if !self.sm[k].enabled {
                continue;
            }
            if self.sm[k].delay > 0 {
                self.sm[k].delay -= 1;
                continue;
            }
            let pc = self.sm[k].pc;
            self.sm[k].cur = pc;
            let instr = self.mem[usize::from(pc)];
            match self.execute(k, instr, false) {
                Done::Stall => {}
                Done::Next(j) => {
                    let s = &mut self.sm[k];
                    s.pc = match j {
                        Some(t) => t,
                        None if pc == s.cfg.wrap_top => s.cfg.wrap_bottom,
                        None => (pc + 1) & 31,
                    };
                }
            }
        }
        self.cycle += 1;
    }

    fn run_to(&mut self, cycle: u64) {
        while self.cycle < cycle {
            self.step();
        }
    }

    /// TXFn: a write to a full FIFO is dropped and sets TXOVER (3.7).
    fn put(&mut self, k: usize, w: u32) {
        let s = &mut self.sm[k];
        if s.fifo.len() >= FIFO as usize {
            s.txover = true;
        } else {
            s.fifo.push_back(w);
        }
    }

    fn rises(&self, gpio: u8) -> Vec<u64> {
        self.edges
            .iter()
            .filter(|e| e.1 == gpio && e.2)
            .map(|e| e.0)
            .collect()
    }

    fn level_at(&self, gpio: u8, cycle: u64) -> bool {
        // The level set by the last change at or before `cycle`.
        self.edges
            .iter()
            .filter(|e| e.1 == gpio && e.0 <= cycle)
            .last()
            .is_some_and(|e| e.2)
    }

    /// `SMx_ADDR` of machine `k` (see [`Pio::addr_shows_current`]).
    fn addr(&self, k: usize) -> u8 {
        let s = &self.sm[k];
        if s.delay > 0 && self.addr_shows_current {
            s.cur
        } else {
            s.pc
        }
    }

    /// Motor `m`'s rising edges, each signed by the DIR level at it
    /// (high: +1).
    fn signed_rises(&self, m: usize) -> i64 {
        let mut dir = false;
        let mut n = 0;
        for e in &self.edges {
            if e.1 == dir_pin(m) {
                dir = e.2;
            } else if e.1 == step_pin(m) && e.2 {
                n += if dir { 1 } else { -1 };
            }
        }
        n
    }

    /// The exact halt as `kiseki-fw-rp`'s `Steps::halt` does it: every
    /// machine stopped (one CTRL write; the settle, [`HALT_SETTLE`], is
    /// instant here), then per machine its address, TX level and STEP
    /// level read, `FJOIN_TX` cleared (both FIFOs emptied if
    /// [`Pio::join_flushes`]), Y read by forced `mov isr, y` and `push`
    /// with STEP at its level (`None` unless the RX FIFO then holds exactly
    /// one word: `FLEVEL`); a pulse in progress held [`HALT_HOLD`] cycles
    /// more; then `jmp 0 side 0` (STEP low). Returns each machine's count
    /// and the cycle of the stop.
    fn halt<const M: usize>(&mut self, enc: &Encoder<M, 125>) -> ([Unplayed; M], u64) {
        for s in &mut self.sm {
            s.enabled = false;
        }
        let at = self.cycle;
        let mut out = [Unplayed::default(); M];
        let mut any_high = false;
        for (m, o) in out.iter_mut().enumerate() {
            let addr = self.addr(m);
            let fifo = self.sm[m].fifo.len() as u32;
            let high = self.pins >> step_pin(m) & 1 != 0;
            any_high |= high;
            if self.join_flushes {
                self.sm[m].fifo.clear();
                self.sm[m].rx.clear();
            }
            self.exec(m, with_side(EXEC_MOV_ISR_Y, high));
            let before = self.sm[m].rx.len();
            self.exec(m, with_side(EXEC_PUSH, high));
            // The RX level read: after the settle the level now; by the
            // next load the level from before the `push`.
            let level = if self.rx_settle {
                self.sm[m].rx.len()
            } else {
                before
            };
            let y = if level == 1 {
                self.sm[m].rx.pop_front()
            } else {
                None
            };
            *o = enc.unplayed(
                m,
                &Stopped {
                    addr,
                    fifo,
                    y,
                    step_high: high,
                },
            );
        }
        if any_high {
            // A disabled machine does nothing: only time passes.
            self.run_to(self.cycle + u64::from(HALT_HOLD));
        }
        for m in 0..M {
            self.exec(m, EXEC_JMP_TOP);
            if self.join_flushes {
                self.sm[m].fifo.clear();
            }
        }
        (out, at)
    }

    /// The arm's drain (`kiseki-fw-rp`'s `drain`): [`FIFO`] forced `pull
    /// noblock` on the stopped machine; `true` when its TX FIFO is then
    /// empty.
    fn drain(&mut self, k: usize) -> bool {
        for _ in 0..FIFO {
            self.exec(k, EXEC_PULL_NOBLOCK);
        }
        self.sm[k].fifo.is_empty()
    }
}

impl TxFifo for Pio {
    fn push(&mut self, m: usize, word: u32) {
        self.put(m, word);
    }
}

const fn step_pin(m: usize) -> u8 {
    (2 * m) as u8 + 2
}
const fn dir_pin(m: usize) -> u8 {
    (2 * m) as u8 + 3
}

fn cfg(m: usize) -> Cfg {
    Cfg {
        in_base: 0,
        sideset_base: step_pin(m),
        sideset_count: SIDESET_COUNT,
        out_base: dir_pin(m),
        out_count: 1,
        set_base: step_pin(m),
        set_count: 1,
        wrap_bottom: WRAP_BOTTOM,
        wrap_top: WRAP_TOP,
    }
}

// ------------------------------------------------------------ encodings

/// The mirror's word by its fields, and on the interpreter: a second
/// machine running it with `IN_BASE` = motor 0's STEP copies every edge of
/// the run-word program's STEP to the mirror pin, one cycle late here (the
/// part adds the input synchroniser's 2 cycles and an output stage),
/// none lost or added.
#[test]
fn mirror_word_and_its_copy() {
    // MOV 101, delay/side-set 0, destination PINS 000, op 00, source PINS 000.
    assert_eq!(MIRROR, 0b101 << 13);
    assert_eq!(MIRROR >> 13, 0b101);
    assert_eq!(MIRROR >> 5 & 7, 0);
    assert_eq!(MIRROR >> 3 & 3, 0);
    assert_eq!(MIRROR & 7, 0);
    // PIO1's memory: the LED chain's program at 0 to 3, the bench images'
    // pulse counter at 28 to 30.
    assert!(MIRROR_AT >= 4 && MIRROR_AT < 28);
    let mirror_pin = 29;
    let m = Cfg {
        in_base: step_pin(0),
        // No side-set: the mirror's machine drives its mirror pin only.
        sideset_count: 0,
        out_base: mirror_pin,
        out_count: 1,
        wrap_bottom: MIRROR_AT,
        wrap_top: MIRROR_AT,
        ..cfg(0)
    };
    let mut r: Rig<1> = Rig::new(6_000, 6_100, [vec![seg(9.3, 0.0, 30)]]);
    r.pio.sm.push(Sm {
        cfg: m,
        pc: MIRROR_AT,
        enabled: true,
        ..r.pio.sm[0].clone()
    });
    r.pio.mem[usize::from(MIRROR_AT)] = MIRROR;
    r.run(6_000, 40);
    r.pio.run_to(r.pio.cycle + 50_000);
    let step: Vec<_> = r.pio.edges.iter().filter(|e| e.1 == step_pin(0)).collect();
    let copy: Vec<_> = r.pio.edges.iter().filter(|e| e.1 == mirror_pin).collect();
    assert!(step.len() > 400, "{}", step.len());
    assert_eq!(step.len(), copy.len());
    for (a, b) in step.iter().zip(&copy) {
        assert_eq!(a.2, b.2);
        assert!(b.0 >= a.0 && b.0 - a.0 <= 1, "{a:?} {b:?}");
    }
}

/// Each program word from its fields (Table 373 and 3.4.2 to 3.4.8),
/// independently of the hex in [`PROGRAM`].
#[test]
fn encodings() {
    // (opcode, side, delay, operand byte)
    let enc = |op: u16, side: u16, delay: u16, arg: u16| op << 13 | side << 12 | delay << 8 | arg;
    let jmp = |cond: u16, addr: u16| cond << 5 | addr;
    let out = |dest: u16, n: u16| dest << 5 | (n & 31);
    let pull_block = 1 << 7 | 1 << 5;
    let mov = |dest: u16, src: u16| dest << 5 | src;
    let (always, not_y, x_dec, y_dec) = (0, 3, 2, 4);
    let (pins, x, y) = (0, 1, 2);
    let osr = 7;
    let want = [
        enc(4, 0, 0, pull_block),
        enc(3, 0, 0, out(x, 15)),
        enc(0, 0, 0, jmp(x_dec, 2)),
        enc(3, 0, 0, out(pins, 1)),
        enc(3, 0, 0, out(y, 5)),
        enc(0, 0, 0, jmp(not_y, 0)),
        enc(0, 0, 0, jmp(y_dec, 7)),
        enc(4, 0, 0, pull_block),
        enc(3, 0, 0, out(x, 16)),
        enc(0, 0, 0, jmp(x_dec, 9)),
        enc(5, 1, 15, mov(y, y)),
        enc(5, 1, 15, mov(y, y)),
        enc(5, 1, 15, mov(y, y)),
        enc(0, 1, 15, jmp(not_y, 0)),
        enc(5, 0, 0, mov(x, osr)),
        enc(0, 0, 0, jmp(x_dec, 15)),
        enc(0, 0, 0, jmp(y_dec, 10)),
    ];
    assert_eq!(PROGRAM, want);
    let _ = always;
    assert_eq!(usize::from(WRAP_TOP) + 1, PROGRAM.len());
    assert_eq!(EXEC_JMP_TOP, enc(0, 0, 0, jmp(0, 0)));
    let set = |dest: u16, d: u16| enc(7, 0, 0, dest << 5 | d);
    assert_eq!(EXEC_SET_PINDIRS_1, set(4, 1));
    assert_eq!(EXEC_SET_PINS_0, set(0, 0));
    assert_eq!(EXEC_SET_PINS_1, set(0, 1));
    // Only the high phase sets STEP; it has no stalling instruction.
    for (i, w) in PROGRAM.iter().enumerate() {
        let high = w >> 12 & 1 == 1;
        assert_eq!(high, HIGH_PHASE.contains(&(i as u8)), "word {i}");
        if high {
            assert_ne!(w >> 13, 4, "a pull in the high phase");
        }
    }
    assert_eq!(PROGRAM[usize::from(PULL_R)] >> 13, 4);
    assert_eq!(PROGRAM[usize::from(PULL_P)] >> 13, 4);
}

// ------------------------------------------------------------ one run

/// The cycle accounting of the module doc, run by the interpreter: for
/// each combination, the DIR write, every rising and falling edge and the
/// next `pull` at the stated cycles.
#[test]
fn cycle_accounting() {
    for &(w, s, i, n, level) in &[
        (0u32, 0u32, 0u32, 1u32, true),
        (5, 3, 0, 2, false),
        (100, 200, 433, 7, true),
        (W_MAX, S_MAX, I_MAX, 31, true),
        (40, 0, 183, 25, false),
        (12, 7, 1, 0, true),
        (W_MAX, 0, 0, 0, false),
    ] {
        let mut p = Pio::new(&[cfg(0)]);
        // DIR starts at the other level, so its write is an edge.
        p.write_pins(dir_pin(0), 1, u32::from(!level));
        p.edges.clear();
        p.put(0, r_word(w, level, n));
        if n > 0 {
            p.put(0, p_word(s, i));
        }
        p.put(0, r_word(0, level, 0));
        p.sm[0].enabled = true;
        p.run_to(u64::from(W_MAX + S_MAX + 40 * (I_MAX + LOOP)));
        let (w, s, i) = (u64::from(w), u64::from(s), u64::from(i));
        let dir: Vec<_> = p.edges.iter().filter(|e| e.1 == dir_pin(0)).collect();
        assert_eq!(dir.len(), 1);
        assert_eq!(dir[0].0, w + u64::from(DIR_AT));
        let rises = p.rises(step_pin(0));
        let falls: Vec<u64> = p
            .edges
            .iter()
            .filter(|e| e.1 == step_pin(0) && !e.2)
            .map(|e| e.0)
            .collect();
        assert_eq!(rises.len(), n as usize);
        assert_eq!(falls.len(), n as usize);
        for (k, (r, f)) in rises.iter().zip(&falls).enumerate() {
            let want = w + s + u64::from(FIRST_EDGE) + k as u64 * (i + u64::from(LOOP));
            assert_eq!(*r, want, "rise {k} of {n}");
            assert_eq!(f - r, u64::from(HIGH));
        }
        // The pull of the next R.
        let next = p.sm[0]
            .pulls
            .iter()
            .filter(|q| q.1 == PULL_R)
            .nth(1)
            .unwrap()
            .0;
        let len = if n == 0 {
            w + u64::from(RUN_IDLE)
        } else {
            w + s
                + u64::from(FIRST_EDGE)
                + (u64::from(n) - 1) * (i + u64::from(LOOP))
                + u64::from(HIGH)
        };
        assert_eq!(next, len);
        // Then stalled at `top` with STEP low.
        assert_eq!(p.sm[0].pc, PULL_R);
        assert!(p.sm[0].txstall);
        assert!(p.pins >> step_pin(0) & 1 == 0);
    }
}

// ------------------------------------------------------------ the rig

const T: u32 = 100;
const CPT: u32 = 125;

fn rules() -> Rules {
    Rules::for_cycles_per_us(CPT).unwrap()
}

/// One sample handed to the output: its window, steps and ideal times.
#[derive(Clone, Debug)]
struct Handed {
    motor: usize,
    at: u32,
    steps: i32,
    /// Ideal rising edges in cycles (exact, from the entry).
    ideal: Vec<f64>,
}

/// The motion tick of `kiseki-fw-rp` in miniature: per tick, read the
/// FIFO levels, evaluate each motor `LEAD_TICKS` ahead (at most two
/// samples per motor, as fw-core's catch-up), encode and write; then fill
/// every motor up to its horizon (the newest window's start for a motor
/// with a stream, its end for one without); the interpreter runs in
/// between. As on the device, each motor's present cycle is read from the
/// device tick (truncated) and its words are stored some cycles later.
struct Rig<const M: usize> {
    pio: Pio,
    enc: Encoder<M, 125>,
    filler: Filler<M>,
    evals: [Evaluator; M],
    segs: [VecDeque<Prepared>; M],
    next: [u32; M],
    /// Per motor, the device tick from which fw-core sees its segments
    /// (the host's message arriving; `None`: from the start). Before it
    /// the motor has no stream.
    arrive: [Option<u32>; M],
    t0: u32,
    handed: Vec<Handed>,
    /// Device ticks from a tick's entry to its first motor's writes (each
    /// further motor 3 later, the end's fills after them).
    write_lag: u32,
    /// Cycles from the present cycle's device tick to the store: the
    /// phase within that device tick (drawn in `0..125`) plus `store_lag`.
    store_lag: u32,
    /// A further delay drawn in `0..store_jit` (the stress tests' varying
    /// latency; 0: none).
    store_jit: u32,
    phase: u64,
    /// The general path only (the straight path's reference).
    general: bool,
    /// Give the encoder the tick's deadline as `kiseki-fw-rp` does
    /// (`Encoder::deadline`); `false`: each sample's own window.
    deadline: bool,
    /// (cursor, window end) after each sample.
    ends: Vec<(u32, u32)>,
    /// Steps written per motor, signed (DIR high = positive: the rig's
    /// level is `steps > 0`).
    written: [i64; M],
    /// Halt probe: at every cycle that is a multiple of `.0` (between the
    /// rig's own writes, as a halt on core 1 is) a copy of the machines is
    /// halted and its count checked ([`Rig::check_halt`]).
    probe: Option<u64>,
    /// Halts checked.
    halts: u64,
    /// Addresses seen at the halts (bit per address).
    seen: u32,
    /// Halted machines whose count was unknown (Y not read).
    unknown: u64,
    /// Halts checked while a motor had samples waiting for room.
    halts_waiting: u64,
}

impl<const M: usize> Rig<M> {
    /// Armed at device tick `t0` (the machines start at cycle 0 there),
    /// segments starting at `start`.
    fn new(t0: u32, start: u32, segs: [Vec<Prepared>; M]) -> Self {
        let cfgs: Vec<Cfg> = (0..M).map(cfg).collect();
        let mut r = Self {
            pio: Pio::new(&cfgs),
            enc: Encoder::new(),
            filler: Filler::new(T).unwrap(),
            // Half a step off the grid: no first step at a window's start.
            evals: [const { Evaluator::new(1 << (FRAC_BITS - 1)) }; M],
            segs: segs.map(VecDeque::from),
            next: [start; M],
            arrive: [None; M],
            t0,
            handed: Vec::new(),
            write_lag: 20,
            store_lag: 40,
            store_jit: 0,
            phase: 0x5DEE_CE66_D1CE_4E5B,
            general: false,
            deadline: true,
            ends: Vec::new(),
            written: [0; M],
            probe: None,
            halts: 0,
            seen: 0,
            unknown: 0,
            halts_waiting: 0,
        };
        r.arm(t0.wrapping_sub(3));
        r
    }

    fn cyc(&self, t: u32) -> u32 {
        t.wrapping_sub(self.t0).wrapping_mul(CPT)
    }

    /// The arm as `kiseki-fw-rp` does it, in the tick entered at `now`:
    /// pins latched (STEP low, DIR low), the first fill up to the horizon,
    /// all machines enabled at cycle 0 (device tick `t0`).
    fn arm(&mut self, now: u32) {
        for m in 0..M {
            self.pio.exec(m, EXEC_SET_PINDIRS_1);
            self.pio.sm[m].cfg.set_base = dir_pin(m);
            self.pio.exec(m, EXEC_SET_PINS_0);
            self.pio.exec(m, EXEC_SET_PINDIRS_1);
            self.pio.exec(m, EXEC_JMP_TOP);
        }
        for m in 0..M {
            assert!(self.pio.drain(m));
        }
        self.pio.edges.clear();
        self.enc.arm([false; M]);
        let due = self.cyc(now.wrapping_add(LEAD_TICKS * T));
        let now_c = self.cyc(now);
        for m in 0..M {
            self.enc.fill(&mut self.pio, m, due, now_c);
        }
        assert_eq!(self.pio.cycle, 0);
        for s in &mut self.pio.sm {
            s.enabled = true;
        }
    }

    /// The present cycle read at device tick `t` (truncated to it), the
    /// interpreter run to the store that follows it.
    fn read_and_store(&mut self, t: u32) -> u32 {
        let c = self.cyc(t);
        self.phase ^= self.phase << 13;
        self.phase ^= self.phase >> 7;
        self.phase ^= self.phase << 17;
        let mut sub = (self.phase % 125) as u32 + self.store_lag;
        if self.store_jit > 0 {
            sub += (self.phase >> 20) as u32 % self.store_jit;
        }
        self.advance(u64::from(c.wrapping_add(sub)));
        c
    }

    /// The machines run to `cycle`, halt-probed on the way if asked.
    fn advance(&mut self, cycle: u64) {
        let Some(every) = self.probe else {
            self.pio.run_to(cycle);
            return;
        };
        while self.pio.cycle < cycle {
            if self.pio.cycle % every == 0 {
                self.check_halt();
            }
            self.pio.step();
        }
    }

    /// A copy of the machines halted now: per motor the steps emitted
    /// (rising edges, signed by DIR) plus the halt's count of steps not
    /// emitted equal the steps written; no rising edge after the stop,
    /// STEP low at the end, and the last pulse at least [`HIGH`] cycles.
    fn check_halt(&mut self) {
        let mut p = self.pio.clone();
        for m in 0..M {
            self.seen |= 1 << self.pio.addr(m);
        }
        let (u, at) = p.halt(&self.enc);
        if (0..M).any(|m| self.enc.waiting(m)) {
            self.halts_waiting += 1;
        }
        for m in 0..M {
            let emitted = p.signed_rises(m);
            let counted = emitted + i64::from(u[m].signed(false));
            assert!(p.rises(step_pin(m)).iter().all(|r| *r < at));
            if u[m].unknown != 0 {
                // Y not read (only on a chip whose forced instructions
                // wait for a delay): the FIFO's words are still exact, the
                // run in progress is somewhere between none and all of it
                // emitted. Its closing `jmp 0 side 0` waited too, so STEP
                // may stay high: the lock-out the firmware latches for an
                // unknown count covers that.
                assert!(
                    p.forced_waits_for_delay || !p.rx_settle,
                    "Y not read at cycle {at}"
                );
                let off = (self.written[m] - counted).unsigned_abs();
                assert!(
                    off <= u64::from(u[m].unknown),
                    "motor {m} at cycle {at}: off {off}"
                );
                self.unknown += 1;
                continue;
            }
            assert_eq!(
                counted,
                self.written[m],
                "motor {m} halted at cycle {at}, addr {} y {} fifo {}",
                self.pio.addr(m),
                self.pio.sm[m].y,
                self.pio.sm[m].fifo.len()
            );
            // A chip whose forced instructions wait for a delay leaves
            // STEP high also when the delay is 13's last one and
            // `SMx_ADDR` already shows `top` (count exact: every step of
            // the run is out): a longer pulse, no further edge.
            if p.forced_waits_for_delay {
                continue;
            }
            assert!(p.pins >> step_pin(m) & 1 == 0);
            let st: Vec<_> = p.edges.iter().filter(|e| e.1 == step_pin(m)).collect();
            if let [.., rise, fall] = st.as_slice() {
                assert!(rise.2 && !fall.2 && fall.0 - rise.0 >= u64::from(HIGH));
            }
        }
        self.halts += 1;
    }

    /// Motor `m`'s segments have reached fw-core by device tick `now`.
    fn arrived(&self, m: usize, now: u32) -> bool {
        self.arrive[m].is_none_or(|a| (now.wrapping_sub(a) as i32) >= 0)
    }

    /// Motor `m` has a stream running or queued at device tick `now`
    /// (fw-core's `motor_busy`; the rig takes a stream in at once, so this
    /// is also when fw-core's `next_sample` is `Some`).
    fn busy(&self, m: usize, now: u32) -> bool {
        self.arrived(m, now) && (!self.evals[m].is_idle() || !self.segs[m].is_empty())
    }

    /// One motion tick entered at device tick `now` (after `t0`).
    fn tick(&mut self, now: u32) {
        let now_c = u64::from(self.cyc(now));
        self.advance(now_c);
        let levels: [u32; M] = core::array::from_fn(|m| self.pio.sm[m].fifo.len() as u32);
        let due = now.wrapping_add(LEAD_TICKS * T);
        if self.deadline {
            self.enc.deadline(self.cyc(due.wrapping_add(T)));
        }
        self.enc.begin(levels);
        for m in 0..M {
            let wc = self.read_and_store(now.wrapping_add(self.write_lag + 3 * m as u32));
            let mut n = 0;
            while (due.wrapping_sub(self.next[m]) as i32) >= 0 && n < 2 && self.arrived(m, now) {
                n += 1;
                if self.evals[m].is_idle() {
                    let Some(p) = self.segs[m].pop_front() else {
                        break;
                    };
                    self.evals[m].load_prepared(&p).unwrap();
                }
                let steps = self.evals[m].advance();
                let at = self.next[m];
                if steps != 0 {
                    let (f, d) = self.evals[m].chord_before_last();
                    let e = self
                        .filler
                        .entry(m, steps, Chord::from_q55(f, d), at)
                        .unwrap();
                    let first =
                        f64::from(self.cyc(e.first)) + f64::from(e.frac) * f64::from(CPT) / 65536.0;
                    let iv = f64::from(e.interval) * f64::from(CPT) / 65536.0;
                    let ideal = (0..steps.unsigned_abs())
                        .map(|i| first + f64::from(i) * iv)
                        .collect();
                    self.handed.push(Handed {
                        motor: m,
                        at,
                        steps,
                        ideal,
                    });
                    let p = place(&e, self.t0, 0, CPT);
                    let ok =
                        self.enc
                            .sample_with(&mut self.pio, m, &p, steps > 0, wc, !self.general);
                    if ok {
                        self.written[m] += i64::from(steps);
                    } else {
                        // Not written (no room; counted lost): one run, so
                        // none of its steps.
                        assert!(p.n <= N_MAX);
                        self.handed.pop();
                    }
                    self.ends.push((self.enc.cursor(m).unwrap(), p.end));
                }
                self.next[m] = self.next[m].wrapping_add(T);
            }
        }
        // The tick's end: every motor filled, its present cycle read just
        // before.
        for m in 0..M {
            let wc = self.read_and_store(now.wrapping_add(self.write_lag + 3 * (M + m) as u32));
            // As `kiseki-fw-rp`: the horizon from fw-core's `next_sample`
            // (running or queued) and `motor_busy`.
            let busy = self.busy(m, now);
            let to = Encoder::<M, 125>::horizon(
                busy.then(|| self.cyc(self.next[m])),
                busy,
                self.cyc(due),
                self.cyc(due.wrapping_add(T)),
            );
            self.enc.fill(&mut self.pio, m, to, wc);
        }
    }

    /// Ticks every period from `from` (device tick) for `n` ticks.
    fn run(&mut self, from: u32, n: u32) -> u32 {
        let mut now = from;
        for _ in 0..n {
            self.tick(now);
            now = now.wrapping_add(T);
        }
        now
    }

    /// Let the machines play out everything written, the waiting samples
    /// written first at further ticks' starts (as `kiseki-fw-rp` does:
    /// a tick without new samples still writes them).
    fn drain(&mut self) {
        let mut now = self.pio.cycle as u32 / CPT + self.t0;
        for _ in 0..16 {
            if !(0..M).any(|m| self.enc.waiting(m)) {
                break;
            }
            now = now.wrapping_add(T);
            self.advance(u64::from(self.cyc(now)));
            let levels: [u32; M] = core::array::from_fn(|m| self.pio.sm[m].fifo.len() as u32);
            if self.deadline {
                let end = now.wrapping_add((LEAD_TICKS + 1) * T);
                self.enc.deadline(self.cyc(end));
            }
            self.enc.begin(levels);
            for m in 0..M {
                let wc = self.read_and_store(now.wrapping_add(self.write_lag + 3 * m as u32));
                self.enc.drain(&mut self.pio, m, wc);
            }
        }
        assert!(
            (0..M).all(|m| !self.enc.waiting(m)),
            "samples still waiting"
        );
        let end = self.pio.cycle + 400 * u64::from(T * CPT);
        self.pio.run_to(end);
    }

    /// The pulse rules on every motor's edges, the DIR level at each step
    /// and the count of steps against what was handed over (signed).
    fn check_rules(&self) {
        let r = rules();
        for m in 0..M {
            let mut rises = Vec::new();
            let mut falls = Vec::new();
            let mut dirs = Vec::new();
            for e in &self.pio.edges {
                if e.1 == step_pin(m) {
                    if e.2 {
                        rises.push(e.0)
                    } else {
                        falls.push(e.0)
                    }
                } else if e.1 == dir_pin(m) {
                    dirs.push((e.0, e.2));
                }
            }
            assert_eq!(rises.len(), falls.len(), "motor {m}: STEP left high");
            for (a, b) in rises.iter().zip(&falls) {
                assert_eq!(b - a, u64::from(HIGH), "motor {m}: STEP high");
            }
            for (f, x) in falls.iter().zip(rises.iter().skip(1)) {
                assert!(
                    x - f >= u64::from(r.min_period() - HIGH),
                    "motor {m}: STEP low {} at {x}",
                    x - f
                );
            }
            for w in rises.windows(2) {
                assert!(
                    w[1] - w[0] >= u64::from(r.min_period()),
                    "motor {m}: period {}",
                    w[1] - w[0]
                );
            }
            // Edges are recorded in time order, so the neighbours of a cycle
            // are found by halving: a scan per step makes long runs quadratic.
            for &(d, _) in &dirs {
                if let Some(f) = falls[..falls.partition_point(|f| *f <= d)].last() {
                    assert!(
                        d - f >= u64::from(r.dir_setup()),
                        "motor {m}: DIR hold {}",
                        d - f
                    );
                }
                if let Some(x) = rises.get(rises.partition_point(|x| *x < d)) {
                    assert!(
                        x - d >= u64::from(r.dir_setup()),
                        "motor {m}: DIR setup {}",
                        x - d
                    );
                }
            }
            // Steps per direction against the samples handed over, in order
            // (those still waiting for room, the last ones, never played:
            // core 1 stopped writing).
            let mine: Vec<&Handed> = self.handed.iter().filter(|h| h.motor == m).collect();
            let played = mine.len() - usize::from(self.enc.queues[m].len);
            let want: Vec<bool> = mine[..played]
                .iter()
                .flat_map(|h| core::iter::repeat_n(h.steps > 0, h.steps.unsigned_abs() as usize))
                .collect();
            assert_eq!(rises.len(), want.len(), "motor {m}: steps");
            for (x, fwd) in rises.iter().zip(&want) {
                let changes = &dirs[..dirs.partition_point(|d| d.0 <= *x)];
                assert_eq!(
                    changes.last().is_some_and(|d| d.1),
                    *fwd,
                    "motor {m}: DIR at {x}"
                );
            }
        }
        for s in &self.pio.sm {
            assert!(!s.txover, "a write to a full FIFO");
        }
    }

    /// Each rising edge within half a cycle per step (and half for the
    /// first) of its ideal time.
    fn check_ideal(&self) -> f64 {
        let mut worst = 0f64;
        for m in 0..M {
            let rises = self.pio.rises(step_pin(m));
            let ideal: Vec<(usize, f64)> = self
                .handed
                .iter()
                .filter(|h| h.motor == m)
                .flat_map(|h| h.ideal.iter().copied().enumerate())
                .collect();
            assert_eq!(rises.len(), ideal.len());
            for (x, (i, t)) in rises.iter().zip(ideal) {
                let err = (*x as f64 - t).abs();
                let tol = 0.5 * (i as f64 + 1.0) + 0.01;
                assert!(err <= tol, "motor {m}: step {i} at {x}, ideal {t}");
                worst = worst.max(err);
            }
        }
        worst
    }

    /// Each rising edge within rounding of its ideal time or later by at
    /// most `push` cycles (a rule only delays a step); returns how many
    /// were later than rounding.
    fn check_ideal_or_later(&self, push: u32) -> u32 {
        let mut later = 0;
        for m in 0..M {
            let rises = self.pio.rises(step_pin(m));
            let ideal: Vec<(usize, f64)> = self
                .handed
                .iter()
                .filter(|h| h.motor == m)
                .flat_map(|h| h.ideal.iter().copied().enumerate())
                .collect();
            assert_eq!(rises.len(), ideal.len());
            for (x, (i, t)) in rises.iter().zip(ideal) {
                let err = *x as f64 - t;
                let tol = 0.5 * (i as f64 + 1.0) + 0.01;
                assert!(err >= -tol, "motor {m}: step {i} early at {x}, ideal {t}");
                assert!(
                    err <= tol + f64::from(push),
                    "motor {m}: step {i} at {x}, ideal {t}"
                );
                if err > tol {
                    later += 1;
                }
            }
        }
        later
    }
}

/// A segment of `ticks` samples: start speed `v` steps per tick, change
/// `a` per tick (Q.55 terms).
fn seg(v: f64, a: f64, ticks: u32) -> Prepared {
    let one = (1i64 << FRAC_BITS) as f64;
    Prepared {
        d1: (v * one) as i64,
        d2: (a * one) as i64,
        d3: 0,
        duration: ticks,
    }
}

/// For every step count from 0 to 25 per sample and both directions: the
/// steps of every window land within the rounding of their ideal times
/// (which lie in the window), so each window has the evaluator's count;
/// and every window is exactly 12 500 cycles on the machine: after each
/// sample the cursor is at the window's end, or short of it by less than
/// a tail (the next run's wait takes the rest).
#[test]
fn steady_counts_0_to_25_both_directions() {
    for n in 0..=25i32 {
        for sign in [1i32, -1] {
            // A fraction off the integer speed so the phase moves.
            let v = match n {
                0 => 0.0,
                25 => f64::from(sign) * 24.99,
                _ => f64::from(sign) * (f64::from(n) - 0.37),
            };
            let mut r: Rig<1> = Rig::new(1_000, 1_500, [vec![seg(v, 0.0, 60)]]);
            r.run(1_000, 80);
            assert!(!r.pio.sm[0].txstall, "n {n}: stalled while ticking");
            r.drain();
            r.check_rules();
            let st = r.enc.stats();
            assert_eq!(
                (st.lost, st.late, st.moved, st.rearms),
                (0, 0, 0, 0),
                "n {n} sign {sign}"
            );
            r.check_ideal();
            for h in &r.handed {
                let (a, b) = (f64::from(r.cyc(h.at)), f64::from(r.cyc(h.at + T)));
                // The entry's reciprocal (2^-12) may carry the last step a
                // few cycles past the window's end.
                assert!(
                    h.ideal.iter().all(|t| *t >= a && *t <= b + 4.0),
                    "n {n}: ideal outside its window: {:?} {a} {b}",
                    h.ideal
                );
            }
            for (c, e) in &r.ends {
                // Short of the end by less than a tail, or past it by at
                // most the last step's rounding and high phase.
                let short = e.wrapping_sub(*c) as i32;
                assert!(
                    short < (rules().min_run() + FIRST_EDGE) as i32 && short >= -(13 + HIGH as i32),
                    "n {n}: cursor {c} window end {e}"
                );
            }
            let total: u32 = r.handed.iter().map(|h| h.steps.unsigned_abs()).sum();
            assert_eq!(r.pio.rises(step_pin(0)).len() as u32, total);
            assert_eq!(st.steps, total);
            assert!(f64::from(total) >= 60.0 * v.abs() - 1.0);
            if n > 0 && sign > 0 {
                assert_eq!(st.dir_changes, 1);
            }
        }
    }
}

/// Rounding: at 25 steps a sample, the 25th step is at most 12.5 cycles
/// (100 ns) from its ideal time; the bound is half a cycle per step.
#[test]
fn rounding_at_25_steps() {
    let mut r: Rig<1> = Rig::new(1_000, 1_500, [vec![seg(24.97, 0.0, 200)]]);
    r.run(1_000, 220);
    r.drain();
    r.check_rules();
    let worst = r.check_ideal();
    assert!(worst <= 12.5 + 0.01, "worst {worst} cycles");
}

/// Accelerating, constant and reversing moves on four motors together
/// (as an evaluator plays them): every step played once, in its
/// direction, within the rules; reversals move steps only by the DIR
/// rules; no stall, no lost step, no write to a full FIFO.
#[test]
fn moves_accelerating_constant_reversing() {
    let segs = [
        vec![
            seg(0.0, 0.05, 400),
            seg(20.0, 0.0, 300),
            seg(20.0, -0.05, 400),
        ],
        vec![
            seg(3.0, 0.0, 500),
            seg(3.0, -0.02, 300),
            seg(-3.0, 0.0, 300),
        ],
        vec![seg(24.5, -0.1, 490)],
        vec![seg(-0.5, 0.0, 200), seg(1.0, -0.004, 600)],
    ];
    let mut r: Rig<4> = Rig::new(10_000, 10_300, segs);
    r.run(10_000, 1_300);
    for sm in &r.pio.sm {
        assert!(!sm.txstall, "a machine stalled while ticks came on time");
    }
    r.drain();
    r.check_rules();
    r.check_ideal_or_later(4 * CPT);
    let s = r.enc.stats();
    assert_eq!(s.lost, 0);
    assert_eq!(s.rearms, 0);
    assert!(s.dir_changes >= 3);
    assert!(s.fifo_max <= FIFO);
    let total: u32 = r.handed.iter().map(|h| h.steps.unsigned_abs()).sum();
    assert_eq!(s.steps, total);
}

/// Random entries over 10 000 samples (speed, direction and phase drawn
/// per segment, ticks with up to 60 us of entry lateness and catch-up):
/// every rising edge where the rules put it, each within rounding of its
/// ideal time unless a rule moved it (counted), every count exact.
#[test]
fn random_samples() {
    let mut s = 0x2545_F491_4F6C_DD1Du64;
    let mut rnd = |n: u64| {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s % n
    };
    let mut segs: [Vec<Prepared>; 2] = [Vec::new(), Vec::new()];
    for m in 0..2 {
        let mut ticks = 0;
        while ticks < 5_000 {
            let len = 1 + rnd(80) as u32;
            let v = (rnd(5_000) as f64 / 100.0) - 25.0;
            let v = v.clamp(-24.9, 24.9);
            segs[m].push(seg(v, 0.0, len));
            ticks += len;
        }
    }
    let mut r: Rig<2> = Rig::new(5_000, 5_300, segs);
    let mut now = 5_000u32;
    for _ in 0..5_200 {
        let late = if rnd(50) == 0 { rnd(60) as u32 } else { 0 };
        r.tick(now + late);
        now += T;
    }
    r.drain();
    r.check_rules();
    let st = r.enc.stats();
    assert_eq!(st.lost, 0);
    assert_eq!(st.rearms, 0);
    let total: u32 = r.handed.iter().map(|h| h.steps.unsigned_abs()).sum();
    assert!(r.handed.len() >= 9_000, "{} samples", r.handed.len());
    assert_eq!(st.steps, total);
    // Against the ideal: within rounding, or later by a rule (counted).
    let pushed = r.check_ideal_or_later(4 * CPT);
    assert!(
        pushed <= st.moved,
        "{pushed} steps moved, {} counted",
        st.moved
    );
}

/// The FIFO never holds more than its 8 words, also with catch-up (a tick
/// late by up to 99 us, so the next evaluates two samples per motor) and
/// reversals at 25 steps a sample: no write is ever dropped.
#[test]
fn fifo_room_with_catch_up_and_reversals() {
    let segs = [
        vec![
            seg(24.6, 0.0, 30),
            seg(-24.6, 0.0, 30),
            seg(24.6, 0.0, 30),
            seg(-24.6, 0.0, 30),
        ],
        vec![seg(1.2, 0.0, 120)],
    ];
    let mut r: Rig<2> = Rig::new(2_000, 2_300, segs);
    let mut now = 2_000u32;
    for k in 0..200u32 {
        let late = if k % 7 == 3 { 99 } else { 0 };
        r.tick(now + late);
        now += T;
    }
    r.drain();
    r.check_rules();
    assert!(r.enc.stats().fifo_max <= FIFO);
    assert_eq!(r.enc.stats().lost, 0);
    let total: u32 = r.handed.iter().map(|h| h.steps.unsigned_abs()).sum();
    assert_eq!(r.enc.stats().steps, total);
}

/// The dead-man: ticks stop at a random point while moving; every machine
/// plays what it holds and stalls at `top` with STEP low, its last edge and
/// its stall at most three periods after the last tick's entry (plus the
/// rounding and DIR setup a rule can add, and the pulse). Motor 3 has a
/// stream queued 50 ms ahead (fw-core's `next_sample` gives its start):
/// filled no further than a motor without one, it holds only runs without
/// steps and stalls by the same bound.
#[test]
fn dead_man_last_edge_bound() {
    for stop in [3u32, 17, 40, 41, 77, 150] {
        let segs = [
            vec![seg(12.3, 0.0, 300)],
            vec![seg(0.0, 0.01, 300)],
            vec![seg(24.9, 0.0, 300)],
            vec![seg(10.0, 0.0, 300)],
        ];
        let mut r: Rig<4> = Rig::new(3_000, 3_200, segs);
        r.next[3] = 3_200 + 50_000;
        let last = r.run(3_000, stop) - T;
        r.drain();
        // The last window ends 3 periods after the last entry; its last
        // step is within it (plus rounding, plus a DIR setup if a rule
        // moved it), STEP falls 64 cycles later.
        let bound = u64::from(r.cyc(last + 3 * T)) + 13 + u64::from(rules().dir_setup() + HIGH);
        for m in 0..4 {
            if let Some(x) = r.pio.edges.iter().filter(|e| e.1 == step_pin(m)).last() {
                assert!(
                    x.0 <= bound,
                    "stop {stop} motor {m}: edge at {} > {bound}",
                    x.0
                );
            }
            let at = r.pio.sm[m].stalled_at.unwrap();
            assert!(
                at <= bound,
                "stop {stop} motor {m}: stalled at {at} > {bound}"
            );
            assert_eq!(r.pio.sm[m].pc, PULL_R);
            assert!(r.pio.sm[m].txstall);
            assert!(r.pio.pins >> step_pin(m) & 1 == 0);
        }
        assert!(r.pio.rises(step_pin(3)).is_empty());
        r.check_rules();
    }
}

/// A stream queued for later is filled exactly as far as a motor without
/// one, the newest window's end, at every tick (fw-core's `next_sample`
/// gives its start, 50 ms ahead); once its start comes within reach the
/// fill stops a DIR setup before it, and its steps play exactly.
#[test]
fn queued_stream_is_filled_no_further_than_an_idle_motor() {
    let segs = [Vec::new(), vec![seg(7.3, 0.0, 200)]];
    let mut r: Rig<2> = Rig::new(10_000, 10_000, segs);
    let start = 10_000 + 50_000 + 37;
    r.next[1] = start;
    let mut now = 10_000;
    for _ in 0..600 {
        r.tick(now);
        let reach = r.cyc(now + 3 * T);
        let (c0, c1) = (r.enc.cursor(0).unwrap(), r.enc.cursor(1).unwrap());
        assert!(
            (reach.wrapping_sub(c1) as i32) >= 0,
            "tick {now}: {c1} past {reach}"
        );
        if (start.wrapping_sub(now + 3 * T) as i32) > 0 {
            assert_eq!(c1, c0, "tick {now}: queued and idle filled differently");
        }
        now += T;
    }
    r.drain();
    r.check_rules();
    assert!(r.check_ideal() < 13.0);
    assert_eq!(r.enc.stats().moved, 0);
}

/// The race of the D1 review: a stream that reaches fw-core just as its
/// motor was judged idle (filled to the newest window's end), its start
/// any distance from 0 to 700 us ahead, at every phase against the tick
/// grid. Its first steps may wait behind the runs without steps already
/// written: they come later than their ideal times, are counted (moved or
/// late) and are never dropped; the pulse rules hold.
#[test]
fn stream_arriving_within_the_lead_is_delayed_and_counted_never_dropped() {
    let mut delayed = 0;
    let mut longest = 0;
    for lead in (0..700u32).step_by(20) {
        for ph in (0..100u32).step_by(17) {
            let s = 9_000 + 3_000 + ph;
            let mut r: Rig<1> = Rig::new(9_000, s, [vec![seg(12.3, 0.0, 50)]]);
            r.arrive[0] = Some(s - lead);
            r.run(9_000, 100);
            r.drain();
            r.check_rules();
            let st = r.enc.stats();
            assert_eq!(st.lost, 0, "lead {lead} phase {ph}");
            let handed: u32 = r.handed.iter().map(|h| h.steps.unsigned_abs()).sum();
            assert_eq!(handed, 50 * 12 + 15, "lead {lead} phase {ph}");
            assert_eq!(r.pio.rises(step_pin(0)).len() as u32, handed);
            let later = r.check_ideal_or_later(125_000);
            if later > 0 {
                delayed += 1;
                longest = longest.max(lead);
                assert!(
                    st.moved + st.late >= 1,
                    "lead {lead} phase {ph}: {later} steps later, none counted"
                );
            }
        }
    }
    // Only a start closer than the lead plus a period can be caught.
    assert!(delayed > 0, "the race never delayed a step");
    assert!(longest <= 300, "a step delayed with a lead of {longest} us");
}

/// Any words at all: STEP is high exactly 64 cycles per rising edge, and
/// one R and P pair lasts at most `W + S + 31 (I + 67) + 75` cycles
/// (2 132 039 for 16-bit `S` and `I`): the bound of the dead-man for
/// malformed words.
#[test]
fn arbitrary_words_keep_the_pulse_and_the_bound() {
    let mut s = 0x9E37_79B9_7F4A_7C15u64;
    let mut rnd = || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s as u32
    };
    for _ in 0..12 {
        let mut p = Pio::new(&[cfg(0)]);
        // Small fields mostly, so the run is short enough to interpret.
        let r = rnd() & !0x7FF8;
        let pw = rnd() & 0x00FF_00FF;
        p.put(0, r);
        if r >> 16 & 31 != 0 {
            p.put(0, pw);
        }
        p.sm[0].enabled = true;
        let bound =
            u64::from(r & 0x7FFF) + u64::from(pw & 0xFFFF) + 31 * (u64::from(pw >> 16) + 67) + 75;
        p.run_to(bound + 10);
        assert_eq!(p.sm[0].pc, PULL_R, "words {r:#x} {pw:#x}");
        let rises = p.rises(step_pin(0));
        let falls: Vec<u64> = p
            .edges
            .iter()
            .filter(|e| e.1 == step_pin(0) && !e.2)
            .map(|e| e.0)
            .collect();
        assert_eq!(rises.len(), falls.len());
        for (a, b) in rises.iter().zip(&falls) {
            assert_eq!(b - a, 64);
        }
    }
    // The widest pair, by arithmetic (too long to interpret cycle by
    // cycle in a test): 32 767 + 65 535 + 31 x 65 602 + 75.
    assert_eq!(32_767u64 + 65_535 + 31 * (65_535 + 67) + 75, 2_132_039);
}

/// A late tick (the machine runs dry): it stalls at `top`, no step is lost
/// or doubled, the encoder starts it again (`rearms`) and the steps due
/// meanwhile come late, still within the rules.
#[test]
fn underrun_stalls_and_restarts_without_losing_steps() {
    for gap in [250u32, 400] {
        let segs = [vec![seg(10.4, 0.0, 200)], vec![seg(0.0, 0.0, 200)]];
        let mut r: Rig<2> = Rig::new(4_000, 4_300, segs);
        let now = r.run(4_000, 50);
        // One tick `gap` us late; the following ones on the grid after it.
        r.run(now + gap, 150);
        r.drain();
        r.check_rules();
        assert!(r.pio.sm.iter().any(|s| s.txstall), "gap {gap}: no stall");
        assert!(r.enc.stats().rearms >= 1, "gap {gap}");
        assert_eq!(r.enc.stats().lost, 0, "gap {gap}: {:?}", r.enc.stats());
        let total: u32 = r.handed.iter().map(|h| h.steps.unsigned_abs()).sum();
        assert_eq!(r.pio.rises(step_pin(0)).len() as u32, total);
    }
}

/// The halt of the bench image: machines disabled at any cycle, then
/// `jmp 0 side 0` executed: STEP is low afterwards and no rising edge
/// follows the halt.
#[test]
fn halt_leaves_step_low() {
    for at in (0..6_000u64).step_by(37) {
        let mut r: Rig<1> = Rig::new(6_000, 6_100, [vec![seg(20.6, 0.0, 100)]]);
        r.run(6_000, 3);
        let c = r.pio.cycle + at;
        r.pio.run_to(c);
        r.pio.sm[0].enabled = false;
        r.pio.exec(0, EXEC_JMP_TOP);
        let n = r.pio.rises(step_pin(0)).len();
        r.pio.run_to(c + 50_000);
        assert!(r.pio.pins >> step_pin(0) & 1 == 0);
        assert_eq!(r.pio.rises(step_pin(0)).len(), n);
        assert_eq!(r.pio.sm[0].pc, 0);
    }
}

/// The bench's lock-out during motion (`ks-device halt-test
/// --during-motion`, `pio_gate::Provoke`): a steady move of motor 0, an
/// exact halt after `k` ticks at any phase; the steps handed over (fw-core's
/// position) equal the rising edges a counter on the STEP pin sees plus the
/// halt's dropped count, and no edge follows the halt.
#[test]
fn provoked_halt_during_a_steady_move_accounts_every_step() {
    let mut halts = 0;
    for n in [1.0, 7.0, 16.0, 25.0] {
        for k in [3u32, 4, 9, 20] {
            for extra in (0..12_500u64).step_by(1_597) {
                let mut r: Rig<1> = Rig::new(6_000, 6_100, [vec![seg(n, 0.0, 400)]]);
                r.run(6_000, k);
                let c = r.pio.cycle + extra;
                r.pio.run_to(c);
                let (u, at) = r.pio.halt(&r.enc);
                r.pio.run_to(at + 50_000);
                let handed: i64 = r.handed.iter().map(|h| i64::from(h.steps)).sum();
                let edges = r.pio.rises(step_pin(0)).len() as i64;
                assert_eq!(u[0].unknown, 0);
                assert_eq!(r.enc.stats().lost, 0);
                assert!(r.pio.rises(step_pin(0)).iter().all(|x| *x < at));
                assert_eq!(
                    edges + i64::from(u[0].total()),
                    handed,
                    "n {n} k {k} extra {extra}"
                );
                halts += 1;
            }
        }
    }
    assert_eq!(halts, 4 * 4 * 8);
}

/// No room: a sample that does not fit is not written and its steps are
/// counted lost; the FIFO is never overfilled and the machine's timeline
/// continues from the cursor.
#[test]
fn no_room_waits_then_plays_and_a_full_queue_counts_lost() {
    let mut p = Pio::new(&[cfg(0)]);
    let mut e: Encoder<1, 125> = Encoder::new();
    e.arm([false]);
    e.begin([7]);
    // Before the machines start (the arm's own writes come at negative
    // cycles too): not stalled.
    let now = 0u32.wrapping_sub(1);
    let pl = |k: u32| Placed {
        first: 10_000 + k * 12_500,
        period: 500,
        end: 12_500 + k * 12_500,
        n: 5,
    };
    // One word of room: the sample waits, nothing is written.
    assert!(e.sample(&mut p, 0, &pl(0), true, now));
    assert!(e.waiting(0));
    assert!(p.sm[0].fifo.is_empty());
    assert_eq!(e.cursor(0), Some(0));
    // Two words of room: neither fits; the later one waits behind it.
    e.begin([6]);
    assert!(e.sample(&mut p, 0, &pl(1), true, now));
    assert!(p.sm[0].fifo.is_empty());
    // No fill goes ahead of a waiting sample.
    e.fill(&mut p, 0, 40_000, now);
    assert!(p.sm[0].fifo.is_empty());
    // Waiting samples count as not emitted at a halt.
    let u = e.unplayed(
        0,
        &Stopped {
            addr: 0,
            fifo: 0,
            y: None,
            step_high: false,
        },
    );
    assert_eq!((u.high, u.low, u.unknown), (10, 0, 0));
    // Room: both written in order, by the same paths, at the motor's
    // first write of the tick (here the fill).
    e.begin([0]);
    e.fill(&mut p, 0, 40_000, now);
    assert!(!e.waiting(0));
    let s = e.stats();
    assert_eq!((s.steps, s.lost, s.waited, s.queue_max), (10, 0, 2, 2));
    // The P word never sets bits 14, 15, 30, 31.
    let pw = p.sm[0].fifo[1];
    assert_eq!(pw & 0xC000_C000, 0);
    // A full queue: the fifth sample without room is lost, counted.
    let mut e: Encoder<1, 125> = Encoder::new();
    e.arm([false]);
    e.begin([8]);
    for k in 0..QUEUE as u32 {
        assert!(e.sample(&mut p, 0, &pl(k), true, now));
    }
    assert!(!e.sample(&mut p, 0, &pl(9), true, now));
    let s = e.stats();
    assert_eq!((s.lost, s.waited, s.queue_max), (5, 4, 4));
    // The arm after the halt starts with no queue.
    e.arm([false]);
    assert!(!e.waiting(0));
}

/// `fifo_max` is a level a FIFO really held: nothing from the zero room of
/// an encoder that was never armed, and the words written after that.
#[test]
fn fifo_max_counts_only_real_levels() {
    let mut p = Pio::new(&[cfg(0)]);
    let mut e: Encoder<1, 125> = Encoder::new();
    assert_eq!(e.stats().fifo_max, 0);
    e.arm([false]);
    assert_eq!(e.stats().fifo_max, 0);
    let now = 0u32.wrapping_sub(1);
    let pl = Placed {
        first: 10_000,
        period: 500,
        end: 12_500,
        n: 5,
    };
    assert!(e.sample(&mut p, 0, &pl, true, now));
    let words = p.sm[0].fifo.len() as u32;
    assert!(words > 0 && words < FIFO);
    assert_eq!(e.stats().fifo_max, words);
    // A new arm (after a halt, the FIFOs emptied) keeps the maximum.
    e.arm([false]);
    assert_eq!(e.stats().fifo_max, words);
    e.begin([words + 1]);
    assert_eq!(e.stats().fifo_max, words + 1);
}

/// [`place`] converts with rounding to the nearest cycle.
#[test]
fn place_rounds() {
    let e = Entry {
        first: 1_050,
        interval: 4 << 16 | 0x8000,
        end: 1_100,
        steps: -3,
        frac: 0x4000,
    };
    let p = place(&e, 1_000, 6, 125);
    assert_eq!(p.first, 50 * 125 - 6 + 31); // 0.25 * 125 = 31.25
    assert_eq!(p.period, 563); // 4.5 * 125 = 562.5, rounded up
    assert_eq!(p.end, 100 * 125 - 6);
    assert_eq!(p.n, 3);
    assert!(Rules::for_cycles_per_us(128).is_none());
    assert_eq!(rules().min_period(), 250);
}

// ------------------------------------------------------------ fix round

/// Random segments for `motors` motors over `ticks` ticks (speeds up to
/// 24.9 steps a tick both ways, some ramps).
fn random_segs<const M: usize>(seed: u64, ticks: u32, ramps: bool) -> [Vec<Prepared>; M] {
    let mut s = seed;
    let mut rnd = |n: u64| {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s % n
    };
    core::array::from_fn(|_| {
        let mut v = Vec::new();
        let mut t = 0;
        let mut speed = 0.0f64;
        while t < ticks {
            let len = 1 + rnd(200) as u32;
            let target = (rnd(5_000) as f64 / 100.0 - 25.0).clamp(-24.9, 24.9);
            let p = if ramps && rnd(2) == 0 {
                let a = (target - speed) / f64::from(len);
                seg(speed, a, len)
            } else {
                seg(target, 0.0, len)
            };
            speed = target;
            v.push(p);
            t += len;
        }
        v
    })
}

/// Ticks from `from` for `n` ticks, one in `every` late by up to
/// `late_max` us; a tick never enters before the previous one's body
/// ended (30 us after its entry): a late tick delays the next.
fn run_late<const M: usize>(
    r: &mut Rig<M>,
    seed: u64,
    from: u32,
    n: u32,
    every: u64,
    late_max: u64,
) {
    let mut s = seed;
    let mut rnd = |k: u64| {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s % k
    };
    let mut prev: Option<u32> = None;
    for k in 0..n {
        let nominal = from + k * T;
        let late = if rnd(every) == 0 {
            rnd(late_max) as u32
        } else {
            0
        };
        let mut at = nominal + late;
        if let Some(p) = prev {
            at = at.max(p + 30);
        }
        r.tick(at);
        prev = Some(at);
    }
}

/// Finding 1 of the review (the reviewer's case, seed 0xabcd0006: late
/// ticks one in five up to 200 us, the store's delay varying): re-anchors
/// close together, on a timeline the encoder only estimates, never bring a
/// period, a STEP low time, a DIR hold or a DIR setup below the rules, and
/// every step handed over is played once. Also with one late tick in ten
/// and in three.
#[test]
fn reanchors_keep_the_pulse_rules() {
    for (i, (every, late_max)) in [(5u64, 300u64), (10, 300), (3, 250)].iter().enumerate() {
        let seed = 0xABCD_0006 + i as u64;
        let segs = random_segs::<4>(seed, 1_600, false);
        let mut r: Rig<4> = Rig::new(20_000, 20_300, segs);
        r.write_lag = 2;
        r.store_lag = 30;
        r.store_jit = 300;
        r.phase = seed;
        run_late(&mut r, seed ^ 0x55, 20_000, 1_700, *every, *late_max);
        r.drain();
        assert!(r.enc.stats().rearms > 0, "seed {seed:#x}: no re-anchor");
        r.check_rules();
        let total: u32 = r.handed.iter().map(|h| h.steps.unsigned_abs()).sum();
        assert_eq!(r.enc.stats().steps, total);
    }
}

/// Two re-anchors close together, the mechanism of finding 1: the first
/// restart's words stored late in their device tick (the machine's
/// timeline then runs behind the encoder's estimate), the second tick
/// late again by every lateness from 100 to 400 us, its words stored at
/// once, so that in some of them the encoder sees a stall while the
/// machine still plays its last run. The rules hold in every one.
#[test]
fn two_close_reanchors_keep_the_pulse_rules() {
    let mut second = 0;
    for l2 in 100..400u32 {
        let segs = [vec![seg(24.6, 0.0, 400)]];
        let mut r: Rig<1> = Rig::new(30_000, 30_200, segs);
        r.write_lag = 1;
        let now = r.run(30_000, 20) + 260;
        r.store_lag = 290;
        r.tick(now);
        let first = r.enc.stats().rearms;
        r.store_lag = 0;
        r.tick(now + l2);
        if r.enc.stats().rearms > first {
            second += 1;
        }
        r.store_lag = 40;
        r.run(now + l2 + T, 30);
        r.drain();
        r.check_rules();
    }
    assert!(second > 50, "{second} second re-anchors");
}

/// The re-anchor's estimate ([`REANCHOR`]): a motor whose machine
/// stalled while it had no steps (its stream not started yet) restarts
/// when its words are stored, between the present cycle plus `store_lag`
/// and plus `store_lag + 124`; the steps that follow keep the restarted
/// timeline, so they land within about 70 cycles of their ideal times on
/// either side (plus rounding), not the whole store delay late.
#[test]
fn reanchor_places_the_restarted_timeline() {
    let mut worst = 0f64;
    for seed in 0..24u64 {
        // Motor 0's stream runs 3 000 ticks without steps first: filled to
        // its next sample less a DIR setup, so a tick 260 us late stalls
        // it.
        let segs = [vec![seg(0.0, 0.0, 3_000), seg(7.3, 0.0, 200)]];
        let mut r: Rig<1> = Rig::new(40_000, 40_100, segs);
        r.write_lag = 1;
        r.store_lag = 40;
        r.phase = 0x1234_5678 + seed;
        let now = r.run(40_000, 30);
        r.tick(now + 260);
        r.run(now + 3 * T, 3_300);
        r.drain();
        assert!(r.enc.stats().rearms >= 1);
        r.check_rules();
        assert_eq!(r.enc.stats().moved, 0);
        let rises = r.pio.rises(step_pin(0));
        let ideal: Vec<(usize, f64)> = r
            .handed
            .iter()
            .flat_map(|h| h.ideal.iter().copied().enumerate())
            .collect();
        assert_eq!(rises.len(), ideal.len());
        for (x, (i, t)) in rises.iter().zip(ideal) {
            let err = *x as f64 - t;
            let tol = 0.5 * (i as f64 + 1.0) + 72.0;
            assert!(err.abs() <= tol, "seed {seed}: step {i} off by {err}");
            worst = worst.max(err.abs());
        }
    }
    assert!(worst > 20.0, "the store delay not seen: {worst}");
}

/// Finding 2: an idle motor (no stream running or queued) is filled to the
/// newest window's end, as far as a moving motor's last window reaches:
/// one tick 150 us late (its writes 20 us after its entry) stalls neither
/// an idle motor nor a moving one whose windows are on the tick grid. An
/// idle motor stalls only when a tick's fill comes more than about 190 us
/// after the previous tick's (two periods less the 10 us shortest run).
#[test]
fn idle_motor_tolerates_a_late_tick() {
    let tolerance = |late: u32, moving: bool| {
        let segs = if moving {
            [vec![seg(12.3, 0.0, 400)], Vec::new()]
        } else {
            [Vec::new(), Vec::new()]
        };
        // The stream on the tick grid: its windows end a tick after the
        // newest window's start, the best case for a moving motor.
        let mut r: Rig<2> = Rig::new(50_000, 50_000 + 3 * T, segs);
        r.write_lag = 20;
        let now = r.run(50_000, 30);
        r.tick(now + late);
        r.run(now + T + late, 30);
        let stalled = (r.pio.sm[0].txstall, r.pio.sm[1].txstall);
        r.drain();
        r.check_rules();
        stalled
    };
    let (a, b) = tolerance(150, true);
    assert!(
        !a && !b,
        "150 us late: moving stalled {a}, idle stalled {b}"
    );
    let (_, b) = tolerance(160, false);
    assert!(!b, "idle stalled at 160 us");
    let (_, b) = tolerance(185, false);
    assert!(b, "the idle horizon is not where it is stated");
}

/// The straight path writes exactly what the general path writes and
/// leaves the same state, for every sample it takes (and the straight
/// `fill` what the general loop writes), over random states
/// and samples (directions, step counts 0 to 40, periods around the
/// rules and the field's end, first steps around the holds and `S`,
/// FIFO levels, re-anchors); and it takes most of the realistic ones.
#[test]
fn straight_path_matches_the_general_path() {
    #[derive(Default)]
    struct Rec(Vec<(usize, u32)>);
    impl TxFifo for Rec {
        fn push(&mut self, m: usize, word: u32) {
            self.0.push((m, word));
        }
    }
    let mut s = 0x0DDB_1A5E_5BAD_5EEDu64;
    let mut rnd = |n: u64| {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s % n
    };
    let r = rules();
    let mut a: Encoder<2, 125> = Encoder::new();
    a.arm([false, true]);
    let mut b = a;
    let (mut ra, mut rb) = (Rec::default(), Rec::default());
    let mut straight = 0u32;
    let mut samples = 0u32;
    for k in 0..300_000u32 {
        if k % 3 == 0 {
            let lv = [rnd(9) as u32, rnd(9) as u32];
            a.begin(lv);
            b.begin(lv);
        }
        let m = rnd(2) as usize;
        let cur = a.cursor(m).unwrap();
        let first = match rnd(6) {
            0 => cur.wrapping_add(rnd(260) as u32),
            1 => cur.wrapping_add(S_MAX + FIRST_EDGE - 2 + rnd(5) as u32),
            2 => cur.wrapping_sub(rnd(3_000) as u32),
            3 => cur.wrapping_add(rnd(60_000) as u32),
            _ => cur.wrapping_add(rnd(12_500) as u32),
        };
        let n = match rnd(4) {
            0 => rnd(41) as u32,
            _ => 1 + rnd(25) as u32,
        };
        let period = match rnd(5) {
            0 => r.min_period() - 2 + rnd(5) as u32,
            1 => I_MAX + LOOP - 2 + rnd(5) as u32,
            2 => rnd(40_000) as u32,
            _ => r.min_period() + rnd(12_000) as u32,
        };
        let end = first.wrapping_add(rnd(14_000) as u32);
        let level = if rnd(8) == 0 { rnd(2) == 1 } else { m == 1 };
        let now = match rnd(10) {
            0 => cur.wrapping_add(rnd(100) as u32),
            _ => cur.wrapping_sub(1 + rnd(30_000) as u32),
        };
        if k % 7 == 0 {
            // `fill` against its reference: the re-anchor, then the
            // general loop of runs without steps.
            let to = cur.wrapping_add(rnd(40_000) as u32);
            a.fill(&mut ra, m, to, now);
            // The waiting samples first; nothing else while any waits.
            if b.waiting(m) {
                b.drain(&mut rb, m, now);
            }
            if !b.waiting(m) {
                let t = &mut b.tracks[m];
                let _ = Encoder::<2, 125>::reanchor(t, &mut b.counted, now);
                Encoder::<2, 125>::idle_to(t, r, &mut rb, m, to);
            }
        } else {
            let p = Placed {
                first,
                period,
                end,
                n,
            };
            // Would the straight path take it (on a copy)?
            let mut c = a;
            let mut rc = Rec::default();
            if n > 0 && c.straight(&mut rc, m, &p, level, now) {
                straight += 1;
            }
            samples += 1;
            let oa = a.sample_with(&mut ra, m, &p, level, now, true);
            let ob = b.sample_with(&mut rb, m, &p, level, now, false);
            assert_eq!(oa, ob, "sample {k}: result");
        }
        assert_eq!(ra.0, rb.0, "sample {k}: words");
        assert_eq!(a.tracks, b.tracks, "sample {k}: state");
        assert_eq!(a.stats(), b.stats(), "sample {k}: counters");
    }
    // About 9 %: many of these samples end far past their window (periods
    // up to 12 000 cycles), and the straight path leaves every run past
    // `LATE_STOP_US` to the general one.
    assert!(straight > samples / 12, "{straight} of {samples} straight");
    assert!(straight < samples, "every sample straight");
}

/// The rig's runs through both paths give the same edges: random
/// segments with ramps and late ticks, straight path and general path.
#[test]
fn straight_path_same_edges_as_the_general_path() {
    let run = |general: bool| {
        let segs = random_segs::<2>(0xFEED_F00D, 1_500, true);
        let mut r: Rig<2> = Rig::new(60_000, 60_300, segs);
        r.general = general;
        run_late(&mut r, 77, 60_000, 1_600, 40, 120);
        r.drain();
        r.check_rules();
        (r.pio.edges, r.enc.stats())
    };
    let (ea, sa) = run(false);
    let (eb, sb) = run(true);
    assert!(sa.steps > 10_000);
    assert_eq!(sa, sb);
    assert!(ea == eb, "the paths' edges differ");
}

/// Finding 3: slow motors (below 2^-8 step per tick, the filler's slow
/// path, no 64-bit division on the device any more): each step lands where
/// the evaluator's own Q.55 position crosses its microstep, within a
/// cycle and the rounding.
#[test]
fn slow_motors_step_at_the_evaluator_crossings() {
    for v in [0.003_9f64, 0.002, 0.000_7, -0.001_3] {
        let segs = [vec![seg(v, 0.0, 6_000)]];
        let mut r: Rig<1> = Rig::new(70_000, 70_300, segs);
        r.run(70_000, 6_100);
        r.drain();
        r.check_rules();
        let rises = r.pio.rises(step_pin(0));
        assert!(rises.len() >= 4, "{v}: {} steps", rises.len());
        assert_eq!(rises.len(), r.handed.len());
        // The crossing from the evaluator alone: position(t) = 0.5 + v t
        // (half a step off the grid, `Rig::new`), steps where it crosses
        // an integer (forward) or leaves one (backward).
        for (k, x) in rises.iter().enumerate() {
            let i = k as f64 + 1.0;
            let ticks = if v > 0.0 {
                (i - 0.5) / v
            } else {
                (i - 1.0 + 0.5) / -v
            };
            let ideal = f64::from(r.cyc(70_300)) + ticks * f64::from(T * CPT);
            let err = *x as f64 - ideal;
            // Q.24 chord: |d1| truncated to 2^-24, so the crossing within
            // its tick moves by up to x1 / d1^2 2^-24 ticks (< 0.4 cycle
            // here), plus the Q.16 fraction and rounding.
            assert!(err.abs() <= 2.0, "{v}: step {k} at {x}, ideal {ideal:.1}");
        }
    }
}

// ------------------------------------------------------------ exact halt

/// The halt's count at every cycle of a tick, for steady motion at every
/// step count from 0 to 25 per tick, both directions, with either reading
/// of `SMx_ADDR` during a delay: the steps emitted plus the count equal
/// the steps written, no runt pulse, nothing after the stop. Every
/// program address is seen at some halt.
#[test]
fn halt_counts_exactly_at_every_cycle() {
    let mut seen = 0u32;
    let mut halts = 0;
    for n in 0..=25i32 {
        for (k, shows) in [false, true].into_iter().enumerate() {
            let v = if k == 0 { f64::from(n) } else { -f64::from(n) };
            let mut r: Rig<1> = Rig::new(6_000, 6_100, [vec![seg(v, 0.0, 40)]]);
            r.pio.addr_shows_current = shows;
            let now = r.run(6_000, 4);
            r.probe = Some(1);
            r.run(now, 1);
            seen |= r.seen;
            halts += r.halts;
        }
    }
    assert_eq!(seen & 0x1_FFFF, 0x1_FFFF, "addresses seen: {seen:#b}");
    assert!(halts > 50 * 12_000, "{halts}");
}

/// Halts while samples wait for room: every halt exact, the waiting
/// samples counted as not emitted (check_halt), nothing lost.
#[test]
fn halt_counts_waiting_samples_as_not_emitted() {
    // The dead-man test's case that makes samples wait: a stream reaching
    // fw-core at its start, ticks one in three up to 300 us late.
    let mut segs = random_segs::<4>(0xDEAD_0001, 400, true);
    segs[3] = vec![seg(24.3, 0.0, 400), seg(-12.0, 0.0, 300)];
    let mut r: Rig<4> = Rig::new(40_000, 40_300, segs);
    let start = 40_000 + 10_000 + 17;
    r.next[3] = start;
    r.arrive[3] = Some(start);
    r.write_lag = 2;
    r.store_lag = 30;
    r.store_jit = 450;
    r.probe = Some(211);
    run_late(&mut r, 0x5A5B, 40_000, 400, 3, 300);
    assert!(r.enc.stats().waited > 0);
    assert!(
        r.halts_waiting > 50,
        "{} halts with samples waiting",
        r.halts_waiting
    );
    assert_eq!(r.enc.stats().lost, 0);
    r.drain();
    r.check_rules();
}

/// The same on four motors with ramps, reversals and late ticks (stalls
/// and re-anchors), halted every 157 cycles.
#[test]
fn halt_counts_exactly_with_reversals_and_late_ticks() {
    for (i, shows) in [false, true].into_iter().enumerate() {
        let seed = 0x4A17_0001 + i as u64;
        let segs = random_segs::<4>(seed, 200, true);
        let mut r: Rig<4> = Rig::new(6_000, 6_100, segs);
        r.pio.addr_shows_current = shows;
        r.store_jit = 60;
        r.probe = Some(157);
        run_late(&mut r, seed, 6_000, 200, 7, 220);
        assert!(r.halts > 15_000, "{}", r.halts);
        assert_eq!(r.seen & 0x1_FFFF, 0x1_FFFF);
    }
}

/// The halt's own instructions: `mov isr, y` and `push noblock` from
/// their fields (Table 373; 3.4.6 and 3.4.8), and the side-set bit.
#[test]
fn halt_instruction_encodings() {
    let enc = |op: u16, side: u16, arg: u16| op << 13 | side << 12 | arg;
    let (isr, y) = (6, 2);
    assert_eq!(EXEC_MOV_ISR_Y, enc(5, 0, isr << 5 | y));
    // push: bit 7 clear, IfFull and Block clear.
    assert_eq!(EXEC_PUSH, enc(4, 0, 0));
    assert_eq!(with_side(EXEC_PUSH, true), enc(4, 1, 0));
    assert_eq!(
        with_side(with_side(EXEC_MOV_ISR_Y, true), false),
        EXEC_MOV_ISR_Y
    );
    // pull: bit 7 set, IfEmpty and Block clear (3.4.7).
    assert_eq!(EXEC_PULL_NOBLOCK, enc(4, 0, 0x80));
}

/// Before the first arm and for a motor past `M` nothing is counted; a
/// machine stopped at `top` with an empty FIFO owes nothing.
#[test]
fn halt_count_edges() {
    let e: Encoder<1, 125> = Encoder::new();
    let s = Stopped {
        addr: 12,
        fifo: 3,
        y: Some(4),
        step_high: true,
    };
    assert_eq!(e.unplayed(0, &s), Unplayed::default());
    let mut e: Encoder<1, 125> = Encoder::new();
    e.arm([false]);
    assert_eq!(e.unplayed(1, &s), Unplayed::default());
    let s0 = Stopped {
        addr: 0,
        fifo: 0,
        y: Some(9),
        step_high: false,
    };
    assert_eq!(e.unplayed(0, &s0), Unplayed::default());
    let u = Unplayed {
        high: 5,
        low: 2,
        unknown: 0,
    };
    assert_eq!((u.total(), u.signed(false), u.signed(true)), (7, 3, -3));
}

/// Y not read (the RX FIFO empty after the forced `push`): at 10 to 16,
/// where the count needs Y, the run in progress is counted unknown and
/// nothing of it is guessed; the FIFO's words are still counted; before
/// 10 Y is not needed, so nothing is unknown.
#[test]
fn halt_without_y_counts_the_run_unknown() {
    let mut e: Encoder<1, 125> = Encoder::new();
    e.arm([false]);
    let mut io = Pio::new(&[cfg(0)]);
    // Two runs of 7 and 3 steps at DIR high: R, P, R, P.
    let p = |first: u32, n: u32| Placed {
        first,
        period: 400,
        end: first + n * 400,
        n,
    };
    assert!(e.sample(&mut io, 0, &p(2_000, 7), true, 0));
    let c = e.cursor(0).unwrap();
    assert!(e.sample(&mut io, 0, &p(c + 500, 3), true, 0));
    // Only R and P of each run were written: no wait or tail runs.
    assert_eq!(io.sm[0].fifo.len(), 4);
    for addr in 0..=16u8 {
        // At 0 the first run has ended (R and P of the second queued);
        // from 1 to 7 its R is pulled, from 8 on its P too.
        let fifo = match addr {
            1..=7 => 3,
            _ => 2,
        };
        let s = Stopped {
            addr,
            fifo,
            y: None,
            step_high: true,
        };
        let want = match addr {
            0 => Unplayed {
                high: 3,
                low: 0,
                unknown: 0,
            },
            1..=9 => Unplayed {
                high: 10,
                low: 0,
                unknown: 0,
            },
            _ => Unplayed {
                high: 3,
                low: 0,
                unknown: 7,
            },
        };
        assert_eq!(e.unplayed(0, &s), want, "addr {addr}");
    }
}

/// A chip whose forced instructions wait for a running delay (the case
/// 3.5.7 leaves open): a halt in the high phase finds the RX FIFO empty
/// and counts the run unknown, never wrong; everywhere else the count
/// stays exact. With the datasheet's reading (the other tests) no count
/// is ever unknown.
#[test]
fn halt_with_forced_instructions_waiting_for_a_delay() {
    let mut unknown = 0;
    for n in [1i32, 2, 7, 25] {
        for v in [f64::from(n), -f64::from(n)] {
            let mut r: Rig<1> = Rig::new(6_000, 6_100, [vec![seg(v, 0.0, 40)]]);
            r.pio.forced_waits_for_delay = true;
            let now = r.run(6_000, 4);
            r.probe = Some(1);
            r.run(now, 1);
            assert!(r.unknown > 0, "n {n}: no halt in a delay");
            unknown += r.unknown;
        }
    }
    assert!(unknown > 1_000, "{unknown}");
}

/// A running stream whose samples have no steps (a slow motor: Z, the
/// extruder) is filled up to its next sample's instant, as an idle motor:
/// a tick 160 us late does not stall it (filled only to the newest
/// window's start it stalled from about 90 us), and its steps stay exact.
#[test]
fn running_stream_without_steps_tolerates_a_late_tick() {
    for late in [100, 160] {
        let segs = [vec![seg(0.07, 0.0, 400)]];
        let mut r: Rig<1> = Rig::new(50_000, 50_000 + 3 * T, segs);
        r.write_lag = 20;
        let now = r.run(50_000, 30);
        r.tick(now + late);
        r.run(now + T + late, 30);
        assert!(!r.pio.sm[0].txstall, "stalled {late} us late");
        assert_eq!(r.enc.stats().rearms, 0);
        r.drain();
        r.check_rules();
    }
}

/// The dead-man's bound with stalls (delta review, finding 1): ticks one
/// in three late by up to 300 us, the store's delay varying up to 450
/// cycles, and a stream reaching fw-core inside the lead (`lead` before
/// its start, from 0). A late run is moved whole and keeps its period, so
/// a delay carries until a gap, past the newest window's end (this test
/// sees it: the old "300 us plus 1.6 us" is exceeded); the encoder refuses
/// a run whose last step would come more than [`LATE_LIMIT_US`] after its
/// window's end. So once ticks stop at any point, every machine's last
/// rising edge comes at most that limit after the last tick's newest
/// window's end, plus the rounding, a DIR setup and the re-anchor's
/// estimate (2 us here); STEP falls 64 cycles later and the machine
/// stalls at `top` with STEP low.
#[test]
fn dead_man_bound_with_late_ticks_and_streams_inside_the_lead() {
    let r0 = rules();
    let mut past_old = 0;
    let mut worst_past = 0i64;
    let mut cases = 0;
    let mut waited = 0;
    for (seed, lead) in [(1u64, 0u32), (2, 40), (3, 150), (4, 290)] {
        for stop in [150u32, 733] {
            let mut segs = random_segs::<4>(0xDEAD_0000 + seed, 1_600, true);
            segs[3] = vec![seg(24.3, 0.0, 400), seg(-12.0, 0.0, 300)];
            let mut r: Rig<4> = Rig::new(40_000, 40_300, segs);
            let start = 40_000 + 30_000 + 17 * seed as u32;
            r.next[3] = start;
            r.arrive[3] = Some(start - lead);
            r.write_lag = 2;
            r.store_lag = 30;
            r.store_jit = 450;
            r.phase = seed;
            let mut s = seed ^ 0x5A5A;
            let mut rnd = |k: u64| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                s % k
            };
            let mut prev: Option<u32> = None;
            let mut last = 0;
            for k in 0..stop {
                let mut at = 40_000 + k * T;
                if rnd(3) == 0 {
                    at += rnd(300) as u32;
                }
                if let Some(p) = prev {
                    at = at.max(p + 30);
                }
                r.tick(at);
                prev = Some(at);
                last = at;
            }
            let window_end = u64::from(r.cyc(last + 3 * T));
            let old = window_end + 13 + u64::from(r0.dir_setup() + HIGH);
            let bound = window_end + u64::from(r0.late_limit()) + 250;
            // Well past the bound (a full drain is 400 periods).
            r.pio.run_to(bound + u64::from(10 * T * CPT));
            r.check_rules();
            for m in 0..4 {
                if let Some(x) = r.pio.rises(step_pin(m)).last() {
                    assert!(
                        *x <= bound,
                        "seed {seed} stop {stop} motor {m}: rise at {x} > {bound}"
                    );
                    worst_past = worst_past.max(*x as i64 - window_end as i64);
                    if *x + u64::from(HIGH) > old {
                        past_old += 1;
                    }
                }
                let at = r.pio.sm[m].stalled_at.unwrap();
                assert!(at <= bound + u64::from(HIGH), "stall at {at}");
                assert_eq!(r.pio.sm[m].pc, PULL_R);
                assert!(r.pio.pins >> step_pin(m) & 1 == 0);
            }
            // The review's case (ticks 100 to 300 us late, a stream inside
            // the lead) no longer loses a sample: it waits.
            let st = r.enc.stats();
            assert_eq!(st.lost, 0, "seed {seed} stop {stop}: lost");
            waited += st.waited;
            cases += 1;
        }
    }
    assert_eq!(cases, 8);
    assert!(waited > 0, "no sample waited for room");
    // The carried delays are real (the old statement's bound is passed),
    // and stay within the limit.
    assert!(past_old > 0, "no machine ran past the old bound");
    assert!(worst_past <= i64::from(r0.late_limit()) + 250);
}

/// The late limit is enforced: a run that a stall would carry more than
/// [`LATE_LIMIT_US`] past its window's end is not written (counted lost:
/// `InternalError`), and nothing of it reaches the machine.
#[test]
fn a_run_past_the_late_limit_is_refused() {
    let r0 = rules();
    let mut p = Pio::new(&[cfg(0)]);
    let mut e: Encoder<1, 125> = Encoder::new();
    e.arm([false]);
    // The cursor far ahead of the sample (a delay carried this far).
    let now = 0u32.wrapping_sub(1);
    // Far enough ahead that the late limit fits before it.
    let first = 2 * r0.late_limit() + 10_000;
    let ahead = Placed {
        first,
        period: 500,
        end: first + 2_500,
        n: 5,
    };
    assert!(e.sample(&mut p, 0, &ahead, true, now));
    let words = p.sm[0].fifo.len();
    let c = e.cursor(0).unwrap();
    // A sample whose window ended long before the cursor: its last step
    // would be more than the limit late.
    let end = c - r0.late_limit() - 2 * 500 - 10;
    let late = Placed {
        first: end - 2_000,
        period: 500,
        end,
        n: 3,
    };
    assert!(!e.sample(&mut p, 0, &late, true, now));
    assert_eq!(e.stats().lost, 3);
    assert_eq!(p.sm[0].fifo.len(), words);
    assert_eq!(e.cursor(0), Some(c));
    // Just within the limit: written, late.
    let end = c + r0.min_period() + 2 * 500 - r0.late_limit();
    let ok = Placed {
        first: end - 2_000,
        period: 500,
        end,
        n: 3,
    };
    assert!(e.sample(&mut p, 0, &ok, true, now));
    assert_eq!(e.stats().late, 3);
}

/// With the tick's deadline set (as `kiseki-fw-rp` sets it every tick): a
/// run late against its own window by more than [`LATE_STOP_US`] is
/// written and counted overdue (`Late`), with its motor and lateness; one
/// whose last step would pass the newest window's end plus
/// [`LATE_LIMIT_US`] is not written (counted lost), whatever its own
/// window; one just within it is written, also past its own window plus
/// the limit.
#[test]
fn overdue_runs_are_written_and_the_deadline_refuses() {
    let r0 = rules();
    let mut p = Pio::new(&[cfg(0)]);
    let mut e: Encoder<1, 125> = Encoder::new();
    e.arm([false]);
    let now = 0u32.wrapping_sub(1);
    // Far enough ahead that the late limit fits before it.
    let first = 2 * r0.late_limit() + 10_000;
    let ahead = Placed {
        first,
        period: 500,
        end: first + 2_500,
        n: 5,
    };
    assert!(e.sample(&mut p, 0, &ahead, true, now));
    let c = e.cursor(0).unwrap();
    // The newest window ends 20 us after the cursor.
    let newest = c + 2_500;
    e.deadline(newest);
    // Its own window ended the limit and more before: written (the run
    // ends before the deadline), overdue.
    let end = c - r0.late_limit() - 2 * 500 - 10;
    let old = Placed {
        first: end - 2_000,
        period: 500,
        end,
        n: 3,
    };
    assert!(e.sample(&mut p, 0, &old, true, now));
    let s = e.stats();
    assert_eq!((s.lost, s.overdue, s.steps), (0, 1, 8), "{s:?}");
    let (m, past) = e.overdue();
    assert_eq!(m, 0);
    assert!(past > r0.late_limit(), "{past}");
    // Within `late_stop` of its own window: not overdue.
    let c = e.cursor(0).unwrap();
    let end = c + r0.min_period() + 2 * 500 - r0.late_stop() + 10;
    let fine = Placed {
        first: end - 2_000,
        period: 500,
        end,
        n: 3,
    };
    assert!(e.sample(&mut p, 0, &fine, true, now));
    assert_eq!(e.stats().overdue, 1);
    // Its last step past the deadline: refused, nothing written (a
    // machine with room for it).
    let mut p = Pio::new(&[cfg(0)]);
    let mut e: Encoder<1, 125> = Encoder::new();
    e.arm([false]);
    assert!(e.sample(&mut p, 0, &ahead, true, now));
    let words = p.sm[0].fifo.len();
    let c = e.cursor(0).unwrap();
    e.deadline(c.wrapping_sub(r0.late_limit()));
    let past = Placed {
        first: c - 2_000,
        period: 500,
        end: c,
        n: 3,
    };
    assert!(!e.sample(&mut p, 0, &past, true, now));
    assert_eq!(e.stats().lost, 3);
    assert_eq!(p.sm[0].fifo.len(), words);
    // A new arm forgets the deadline (a new cycle origin): each sample's
    // own window again until the next tick sets it.
    e.arm([false]);
    assert_eq!(e.deadline, None);
}

/// K-1114 (check 2): words a halt left in a FIFO never play after the
/// next arm, whether or not changing `FJOIN_TX` flushes (the bench read
/// the TX level 3 right after clearing it). The arm drains explicitly
/// ([`EXEC_PULL_NOBLOCK`], [`FIFO`] times) and checks the FIFO empty;
/// without the drain, on a part that does not flush, the old words would
/// play first.
#[test]
fn rearm_after_a_halt_never_plays_words_from_before_it() {
    for drain in [true, false] {
        let mut extra = 0;
        for stop in (0..9_000u64).step_by(97) {
            let mut p = Pio::new(&[cfg(0)]);
            p.join_flushes = false;
            let mut e: Encoder<1, 125> = Encoder::new();
            assert!(p.drain(0));
            e.arm([false]);
            let now = 0u32.wrapping_sub(1);
            // Two samples: the second's words still queued at most stops.
            for (first, n) in [(400u32, 7u32), (4_400, 9)] {
                let pl = Placed {
                    first,
                    period: 400,
                    end: first + 3_900,
                    n,
                };
                assert!(e.sample(&mut p, 0, &pl, true, now));
            }
            p.sm[0].enabled = true;
            p.run_to(stop);
            let (u, _) = p.halt(&e);
            let before = p.rises(step_pin(0)).len() as u32;
            assert_eq!(before + u[0].total(), 16, "stop {stop}");
            let stale = p.sm[0].fifo.len();
            // The next arm.
            p.exec(0, EXEC_JMP_TOP);
            if drain {
                assert!(p.drain(0), "stop {stop}: FIFO not empty after the drain");
            }
            e.arm([true]);
            let pl = Placed {
                first: 300,
                period: 300,
                end: 1_500,
                n: 3,
            };
            assert!(e.sample(&mut p, 0, &pl, true, now));
            p.sm[0].enabled = true;
            p.run_to(p.cycle + 40_000);
            let after = p.rises(step_pin(0)).len() as u32 - before;
            if drain || stale == 0 {
                assert_eq!(after, 3, "stop {stop}: drain {drain}, {stale} stale words");
            } else if after != 3 {
                extra += 1;
            }
        }
        // Without the drain the old words do play on such a part.
        assert_eq!(extra > 0, !drain);
    }
}

/// The Y read's guard (`FLEVEL`'s RX level exactly one after the forced
/// `push`): an RX FIFO that held a word before the push (a part whose
/// join change does not flush) gives no Y, so the run in progress is
/// counted unknown, never from a stale word.
#[test]
fn halt_with_a_stale_rx_word_counts_unknown() {
    let mut p = Pio::new(&[cfg(0)]);
    p.join_flushes = false;
    let mut e: Encoder<1, 125> = Encoder::new();
    e.arm([false]);
    let now = 0u32.wrapping_sub(1);
    let pl = Placed {
        first: 400,
        period: 400,
        end: 4_300,
        n: 9,
    };
    assert!(e.sample(&mut p, 0, &pl, true, now));
    p.sm[0].enabled = true;
    // In the step loop (address 11 to 16).
    p.run_to(2_100);
    assert!((11..=16).contains(&p.addr(0)), "addr {}", p.addr(0));
    p.sm[0].rx.push_back(0xDEAD);
    let (u, _) = p.halt(&e);
    assert_eq!(u[0].unknown, 9);
    assert_eq!(u[0].total(), 0);
}

/// K-1114 (check 3): the self-test's sweep ([`sweep`]), run on the model
/// with the stop at every planned offset plus a constant (the code between
/// the enable and the halt's stop: 0, 37 and 120 cycles), under both
/// `SMx_ADDR` readings: every one of the 17 addresses is a stop (the bench
/// never saw 3 and 6 with the old 39-cycle steps), so is every cycle of a
/// pulse, and every cycle from 3 before to 3 after each rising and falling
/// edge of both samples. Also the sweep's size: 22 731 halts and 0.54 s
/// of waits, so with the per-round work (about 35 us: the halt, the drain,
/// the encoder, the counter) about 1.4 s at boot. Without the shift (the
/// old waits, 3 cycles a count) addresses are missed.
#[test]
fn halt_sweep_covers_every_address_and_phase() {
    for c_const in [0u64, 37, 120] {
        let (mut addr_next, mut addr_cur) = (0u32, 0u32);
        let mut high = [false; HIGH as usize];
        // [sample][rise, fall][d + 3]
        let mut near = [[[false; 7]; 2]; 2];
        let (mut rounds, mut waits) = (0u64, 0u64);
        for c in 0..sweep::COMBOS {
            let (n, _) = sweep::combo(c);
            // One traced run per shift.
            let mut traces = Vec::new();
            let mut end0 = 0;
            for r in 0..3u32 {
                let mut p = Pio::new(&[cfg(0)]);
                let mut e: Encoder<1, 125> = Encoder::new();
                e.arm([false]);
                let (steps, end) = sweep::write(&mut e, &mut p, 0, c, r).unwrap();
                assert_eq!(steps, n + 1 + n % 5);
                if r == 0 {
                    end0 = end;
                }
                p.sm[0].enabled = true;
                let lim = u64::from(end0) + u64::from(sweep::STRIDE) + c_const + 20;
                let mut tr = Vec::new();
                while p.cycle < lim {
                    p.addr_shows_current = false;
                    let a = p.addr(0);
                    p.addr_shows_current = true;
                    tr.push((a, p.addr(0)));
                    p.step();
                }
                let rises = p.rises(step_pin(0));
                let falls: Vec<u64> = p
                    .edges
                    .iter()
                    .filter(|x| x.1 == step_pin(0) && !x.2)
                    .map(|x| x.0)
                    .collect();
                assert_eq!(rises.len() as u32, steps);
                traces.push((tr, rises, falls));
            }
            for o in sweep::offsets(c, end0) {
                let (q, r) = sweep::wait(o);
                assert_eq!(3 * q - r, o);
                rounds += 1;
                waits += u64::from(3 * q + 2);
                let s = u64::from(3 * q) + c_const;
                let (tr, rises, falls) = &traces[r as usize];
                let (an, ac) = tr[s as usize];
                addr_next |= 1 << an;
                addr_cur |= 1 << ac;
                for (i, x) in rises.iter().enumerate() {
                    let sample = usize::from(i as u32 >= n);
                    let d = s as i64 - *x as i64;
                    if (-3..=3).contains(&d) {
                        near[sample][0][(d + 3) as usize] = true;
                    }
                    if (0..i64::from(HIGH)).contains(&d) {
                        high[d as usize] = true;
                    }
                }
                for (i, x) in falls.iter().enumerate() {
                    let sample = usize::from(i as u32 >= n);
                    let d = s as i64 - *x as i64;
                    if (-3..=3).contains(&d) {
                        near[sample][1][(d + 3) as usize] = true;
                    }
                }
            }
        }
        assert_eq!(addr_next, 0x1_FFFF, "C {c_const}: {addr_next:#x}");
        assert_eq!(addr_cur, 0x1_FFFF, "C {c_const}: {addr_cur:#x}");
        assert!(high.iter().all(|h| *h), "C {c_const}: a pulse cycle missed");
        assert!(
            near.iter().flatten().flatten().all(|h| *h),
            "C {c_const}: an edge cycle missed: {near:?}"
        );
        // The sweep's size (module doc of `kiseki-fw-rp`'s `pio_halt_test`).
        assert!((20_000..27_000).contains(&rounds), "{rounds} rounds");
        let wait_s = waits as f64 / 125e6;
        assert!(wait_s < 0.7, "{wait_s} s of waits");
        let total = wait_s + rounds as f64 * 35e-6;
        assert!(total < 2.0, "about {total} s");
    }
}

/// Decision 4: one tick late enough that the moving motors' machines run
/// dry is one slip per moving motor, nothing lost, the pulse rules kept;
/// the steps after it come later by about the stall, then catch up at
/// the next gap. On-time ticks make no slip.
#[test]
fn an_isolated_late_tick_while_moving_slips_once_and_loses_nothing() {
    let segs: [Vec<Prepared>; 2] = [vec![seg(12.0, 0.0, 40)], vec![seg(-7.5, 0.0, 40)]];
    let mut r: Rig<2> = Rig::new(10_000, 10_300, segs);
    let now = r.run(10_000, 10);
    assert_eq!(r.enc.stats().slips, 0);
    // One tick 330 us late (the next one on the grid again).
    r.tick(now + 330);
    let s = r.enc.stats();
    assert_eq!(s.slips, 2, "{s:?}");
    assert_eq!(s.lost, 0);
    r.run(now + T, 60);
    r.drain();
    r.check_rules();
    let s = r.enc.stats();
    assert_eq!((s.slips, s.lost), (2, 0), "{s:?}");
    assert!(s.moved > 0);
    // Every step within rounding of its ideal time or later by at most the
    // stall (330 us less the machines' margin, plus the restart).
    let later = r.check_ideal_or_later(330 * CPT);
    assert!(later > 0);
}

/// The halt's RX level read after its forced `push`: read by the very
/// next load (stale on the part: the level before the `push`, 0) every
/// halt inside a run with steps counts unknown, never wrong (the
/// lock-out); after the settle, as built, none does.
#[test]
fn halt_rx_level_read_without_the_settle_counts_unknown_never_wrong() {
    for settle in [false, true] {
        let mut r: Rig<1> = Rig::new(6_000, 6_100, [vec![seg(7.0, 0.0, 40)]]);
        r.pio.rx_settle = settle;
        let now = r.run(6_000, 4);
        r.probe = Some(3);
        r.run(now, 2);
        assert!(r.halts > 5_000);
        if settle {
            assert_eq!(r.unknown, 0);
        } else {
            assert!(r.unknown > 1_000, "{}", r.unknown);
        }
    }
}

impl<const M: usize> Rig<M> {
    /// fw-core's ordinary stop (`Late`, `StopMotion`): no further sample
    /// is handed over; what was handed over (written or waiting) plays.
    fn stop_motion(&mut self) {
        for m in 0..M {
            self.segs[m].clear();
            self.evals[m] = Evaluator::new(1 << (FRAC_BITS - 1));
        }
    }

    /// Ticks from `from`; every tick `k` for which `late(k)` is `Some(x)`
    /// enters `x` us after its place on the grid, and the triggers it
    /// overran are lost (the next tick is the first grid point after its
    /// body, 30 us). A run written overdue (`Counters::overdue`, which
    /// `kiseki-fw-rp` turns into `Late`) stops motion after that tick, as
    /// fw-core does. Returns the tick at which `Late` was raised.
    fn run_until_late(
        &mut self,
        from: u32,
        n: u32,
        late: &dyn Fn(u32) -> Option<u32>,
    ) -> Option<u32> {
        let mut at = from;
        let mut raised = None;
        for k in 0..n {
            let entry = at + late(k).unwrap_or(0);
            self.tick(entry);
            if raised.is_none() && self.enc.stats().overdue > 0 {
                raised = Some(k);
                self.stop_motion();
            }
            at = (entry + 30).div_ceil(T) * T;
            at = at.max(entry + 1);
        }
        raised
    }
}

/// Review finding (cut 1): one tick about 330 us late every 20 ticks, four
/// motors at 24 steps a tick. Neither the overrun monitor (three in a row)
/// nor the guard sees it; each such tick slips, and the delay builds up.
/// The encoder counts the first run past `LATE_STOP_US` overdue (`Late`,
/// an ordinary stop) well before the late limit: nothing is lost, every
/// step handed over plays (the position exact), the rules hold.
#[test]
fn spaced_slips_raise_late_before_any_step_is_lost() {
    for v in [24.0f64, 20.0, 16.0] {
        let segs: [Vec<Prepared>; 4] = core::array::from_fn(|m| {
            let s = if m % 2 == 0 { v } else { -v };
            vec![seg(s, 0.0, 4_000)]
        });
        let mut r: Rig<4> = Rig::new(10_000, 10_300, segs);
        let start = 10_000 - 3 + T;
        let raised = r.run_until_late(start, 3_000, &|k| (k >= 50 && k % 20 == 0).then_some(330));
        let s = r.enc.stats();
        assert_eq!(s.lost, 0, "v {v}: {s:?}");
        assert!(s.slips > 0, "v {v}: {s:?}");
        if v == 24.0 {
            assert!(raised.is_some(), "v {v}: no Late: {s:?}");
        }
        r.drain();
        r.check_rules();
        assert_eq!(r.enc.stats().lost, 0);
    }
}

/// The `Late` threshold's margin (delta review, finding 1): a stream that
/// reaches fw-core at its very start has its runs up to about 300 us past
/// their windows (they wait behind the fill already written), so one
/// reaching it at its start or up to 100 us after it plays without `Late`,
/// at every phase and step rate, ticks on time (on this rig the first
/// `Late` comes at about 120 us after the start). The 100 us is the
/// documented margin and fixed here, not derived from [`LATE_STOP_US`]: a
/// threshold of 300 us fails this test. One that reaches fw-core 150 us
/// after that raises `Late` (an ordinary stop): nothing is lost and every
/// step handed over plays (the reported position exact), the rules hold.
#[test]
fn a_stream_reaching_fw_core_at_its_start_plays_without_late() {
    let margin = 100;
    let mut late = 0;
    for v in [3.0f64, 12.3, 24.0, 25.0] {
        for ph in [0u32, 19, 41, 63, 87] {
            for after in (0..=margin).step_by(25).chain([margin + 150]) {
                let s = 9_000 + 3_000 + ph;
                let mut r: Rig<1> = Rig::new(9_000, s, [vec![seg(v, 0.0, 80)]]);
                r.arrive[0] = Some(s + after);
                let raised = r.run_until_late(9_000, 140, &|_| None);
                let st = r.enc.stats();
                let at = format!("v {v} phase {ph} after {after}: {st:?}");
                assert_eq!(st.lost, 0, "{at}");
                if after <= margin {
                    assert_eq!(raised, None, "{at}");
                } else {
                    assert!(raised.is_some(), "{at}");
                    late += 1;
                }
                r.drain();
                r.check_rules();
                let handed: i64 = r.handed.iter().map(|h| i64::from(h.steps)).sum();
                assert_eq!(r.written[0], handed, "{at}");
                assert_eq!(r.pio.signed_rises(0), handed, "{at}");
                if raised.is_none() {
                    assert_eq!(handed, (v * 80.0).round() as i64, "{at}");
                }
            }
        }
    }
    assert_eq!(late, 4 * 5);
}

/// Late ticks at random (one in 3 to 20, up to 400 us late: a tick body
/// on core 1 is far shorter), four motors on random moves, motion stopped
/// at the first overdue run (`Late`) or at three late ticks in a row (the
/// overrun monitor's `Late`): no step is ever lost, so the position stays
/// exact, and the rules hold.
#[test]
fn random_late_ticks_lose_no_step_before_late() {
    let mut late_runs = 0;
    for seed in 1..=24u64 {
        let segs = random_segs::<4>(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1, 3_000, true);
        let mut r: Rig<4> = Rig::new(10_000, 10_300, segs);
        r.store_jit = 400;
        let every = [3u64, 5, 10, 20][seed as usize % 4];
        let mut s = seed | 1;
        let lates: Vec<Option<u32>> = (0..3_000)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                (s % every == 0).then_some(((s >> 8) % 400) as u32)
            })
            .collect();
        // The overrun monitor's `Late`: three late entries in a row.
        let monitor = lates
            .windows(3)
            .position(|w| w.iter().all(|x| x.is_some_and(|x| x > 2)))
            .map(|k| k as u32 + 2);
        let stop = |k: u32| monitor.is_some_and(|m| k > m);
        let mut at = 10_000 - 3 + T;
        let mut stopped = false;
        for k in 0..3_000u32 {
            let late = if stopped {
                0
            } else {
                lates[k as usize].unwrap_or(0)
            };
            let entry = at + late;
            r.tick(entry);
            if !stopped && (r.enc.stats().overdue > 0 || stop(k)) {
                stopped = true;
                late_runs += 1;
                r.stop_motion();
            }
            at = ((entry + 30).div_ceil(T) * T).max(entry + 1);
        }
        let st = r.enc.stats();
        assert_eq!(st.lost, 0, "seed {seed}: {st:?}");
        r.drain();
        r.check_rules();
    }
    assert!(late_runs > 0);
}

/// The motion tick's hot paths against the code they replaced, kept here as
/// the reference: [`Encoder::sample`] (now [`Encoder::quick`] first)
/// against the sample path as it was (waiting samples drained, re-anchor,
/// the queue and room check, then the straight path or the general one),
/// and [`Encoder::fill_each`] against one [`Encoder::fill`] per motor.
/// Step by step over random states and samples, with FIFO levels that make
/// samples wait (the queue, a full queue), late ticks (re-anchors, slips)
/// and the tick's deadline set or not: the words written (and to which
/// motor), the tags and tracks, the queues, the counters and the last
/// overdue run must be identical.
#[test]
fn quick_path_matches_the_old_sample_path() {
    #[derive(Default)]
    struct Rec(Vec<(usize, u32)>);
    impl TxFifo for Rec {
        fn push(&mut self, m: usize, word: u32) {
            self.0.push((m, word));
        }
    }
    /// The sample path before [`Encoder::quick`] (verbatim but for `self`).
    fn old_sample_with<F: TxFifo, const M: usize>(
        e: &mut Encoder<M, 125>,
        io: &mut F,
        m: usize,
        p: &Placed,
        level: bool,
        now: u32,
    ) -> bool {
        if m >= M {
            e.counted.lost = e.counted.lost.wrapping_add(p.n);
            return false;
        }
        if p.n == 0 {
            return true;
        }
        if e.waiting(m) {
            e.drain(io, m, now);
        }
        let (Some(t), Some(q)) = (e.tracks.get_mut(m), e.queues.get_mut(m)) else {
            return false;
        };
        if Encoder::<M, 125>::reanchor(t, &mut e.counted, now) {
            e.counted.slips = e.counted.slips.wrapping_add(1);
        }
        if !q.is_empty() || t.room < Encoder::<M, 125>::need(t, p) {
            if !q.push(Waiting { p: *p, level }) {
                e.counted.lost = e.counted.lost.wrapping_add(p.n);
                return false;
            }
            let c = &mut e.counted;
            c.waited = c.waited.wrapping_add(1);
            c.queue_max = c.queue_max.max(u32::from(q.len));
            return true;
        }
        e.encode(io, m, p, level, now, true)
    }
    let mut s = 0x5EED_0F_C0DE_1121u64;
    let mut rnd = |n: u64| {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s % n
    };
    let r = rules();
    let mut a: Encoder<3, 125> = Encoder::new();
    a.arm([false, true, false]);
    let mut b = a;
    let (mut ra, mut rb) = (Rec::default(), Rec::default());
    let (mut quick, mut waited, mut full, mut slips) = (0u32, 0u32, 0u32, 0u32);
    for k in 0..400_000u32 {
        if k % 4 == 0 {
            // FIFO levels: mostly roomy, often nearly full (samples wait).
            let lv: [u32; 3] = core::array::from_fn(|_| match rnd(4) {
                0 => 6 + rnd(4) as u32,
                _ => rnd(9) as u32,
            });
            a.begin(lv);
            b.begin(lv);
            match rnd(3) {
                0 => {}
                _ => {
                    let d = a.cursor(0).unwrap().wrapping_add(rnd(40_000) as u32);
                    a.deadline(d);
                    b.deadline(d);
                }
            }
        }
        // Mostly the three motors, sometimes one past the table.
        let m = if rnd(500) == 0 { 3 } else { rnd(3) as usize };
        let cur = a.cursor(m.min(2)).unwrap();
        let now = match rnd(8) {
            // A late tick: the machine ran dry.
            0 => cur.wrapping_add(rnd(3_000) as u32),
            _ => cur.wrapping_sub(1 + rnd(30_000) as u32),
        };
        if k % 5 == 0 {
            let to: [u32; 3] = core::array::from_fn(|_| cur.wrapping_add(rnd(40_000) as u32));
            let mask = rnd(8) as u8;
            let at = now;
            a.fill_each(&mut ra, mask, &to, || at);
            for (i, &t) in to.iter().enumerate() {
                if mask & (1 << i) != 0 {
                    b.fill(&mut rb, i, t, at);
                }
            }
        } else {
            let first = match rnd(6) {
                0 => cur.wrapping_add(rnd(260) as u32),
                1 => cur.wrapping_add(S_MAX + FIRST_EDGE - 2 + rnd(5) as u32),
                2 => cur.wrapping_sub(rnd(3_000) as u32),
                3 => cur.wrapping_add(rnd(60_000) as u32),
                _ => cur.wrapping_add(rnd(12_500) as u32),
            };
            let n = match rnd(5) {
                0 => rnd(41) as u32,
                _ => 1 + rnd(25) as u32,
            };
            let period = match rnd(5) {
                0 => r.min_period() - 2 + rnd(5) as u32,
                1 => I_MAX + LOOP - 2 + rnd(5) as u32,
                2 => rnd(40_000) as u32,
                _ => r.min_period() + rnd(12_000) as u32,
            };
            let end = first.wrapping_add(rnd(14_000) as u32);
            let level = if rnd(8) == 0 { rnd(2) == 1 } else { m == 1 };
            let p = Placed {
                first,
                period,
                end,
                n,
            };
            let before = (b.counted.waited, b.counted.lost, b.counted.slips);
            let mut c = a;
            if m < 3 && !a.waiting(m) && n > 0 {
                let mut rc = Rec::default();
                if c.quick(&mut rc, m, &p, level, now) == Quick::Written {
                    quick += 1;
                }
            }
            let oa = a.sample(&mut ra, m, &p, level, now);
            let ob = old_sample_with(&mut b, &mut rb, m, &p, level, now);
            assert_eq!(oa, ob, "step {k}: result");
            waited += u32::from(b.counted.waited != before.0);
            full += u32::from(b.counted.lost != before.1 && !ob);
            slips += u32::from(b.counted.slips != before.2);
        }
        assert_eq!(ra.0, rb.0, "step {k}: words");
        assert_eq!(a.tracks, b.tracks, "step {k}: tracks and tags");
        assert_eq!(a.queues, b.queues, "step {k}: queues");
        assert_eq!(a.stats(), b.stats(), "step {k}: counters");
        assert_eq!(a.overdue(), b.overdue(), "step {k}: overdue");
        assert_eq!(a.deadline, b.deadline, "step {k}: deadline");
    }
    // Every branch of the old path met many times.
    assert!(quick > 10_000, "{quick} quick");
    assert!(waited > 1_000, "{waited} waited");
    assert!(full > 100, "{full} lost");
    assert!(slips > 1_000, "{slips} slips");
}

// ------------------------------------------------------------ groups

/// One motion tick of a precise-pio group image (`kiseki-fw-rp`'s order
/// with `crate::pio_group`): the levels read, each joined leader's room
/// the least of its group's, each schedule's samples encoded once through
/// the fan-out and its members mirrored, then every schedule filled the
/// same way. Joined members get no sample of their own (fw-core).
fn group_tick<const M: usize>(r: &mut Rig<M>, g: &crate::pio_group::PioGroups, now: u32) {
    let now_c = u64::from(r.cyc(now));
    r.advance(now_c);
    let levels: [u32; M] = core::array::from_fn(|m| r.pio.sm[m].fifo.len() as u32);
    let due = now.wrapping_add(LEAD_TICKS * T);
    r.enc.deadline(r.cyc(due.wrapping_add(T)));
    r.enc.begin(levels);
    g.after_begin(&mut r.enc);
    let fol = g.all_followers();
    for m in 0..M {
        if g.is_follower(m) {
            continue;
        }
        let wc = r.read_and_store(now.wrapping_add(r.write_lag + 3 * m as u32));
        let mut n = 0;
        while (due.wrapping_sub(r.next[m]) as i32) >= 0 && n < 2 && r.arrived(m, now) {
            n += 1;
            if r.evals[m].is_idle() {
                let Some(p) = r.segs[m].pop_front() else {
                    break;
                };
                r.evals[m].load_prepared(&p).unwrap();
            }
            let steps = r.evals[m].advance();
            let at = r.next[m];
            if steps != 0 {
                let (f, d) = r.evals[m].chord_before_last();
                let e = r.filler.entry(m, steps, Chord::from_q55(f, d), at).unwrap();
                let first =
                    f64::from(r.cyc(e.first)) + f64::from(e.frac) * f64::from(CPT) / 65536.0;
                let iv = f64::from(e.interval) * f64::from(CPT) / 65536.0;
                let ideal: Vec<f64> = (0..steps.unsigned_abs())
                    .map(|i| first + f64::from(i) * iv)
                    .collect();
                let p = place(&e, r.t0, 0, CPT);
                let since = r.enc.wr(m);
                let ok = r
                    .enc
                    .sample(&mut g.fan_out(&mut r.pio), m, &p, steps > 0, wc);
                g.sync(&mut r.enc, m, since);
                // The leader and its members, each with its direction.
                for k in 0..M {
                    let mine = k == m || (fol & (1 << k) != 0 && group_of(g, k) == Some(m));
                    if !mine {
                        continue;
                    }
                    let s = if g_flip(g, k) { -steps } else { steps };
                    if ok {
                        r.written[k] += i64::from(s);
                        r.handed.push(Handed {
                            motor: k,
                            at,
                            steps: s,
                            ideal: ideal.clone(),
                        });
                    }
                }
            }
            r.next[m] = r.next[m].wrapping_add(T);
        }
    }
    for m in 0..M {
        if g.is_follower(m) {
            continue;
        }
        let wc = r.read_and_store(now.wrapping_add(r.write_lag + 3 * (M + m) as u32));
        let busy = r.busy(m, now);
        let to = Encoder::<M, 125>::horizon(
            busy.then(|| r.cyc(r.next[m])),
            busy,
            r.cyc(due),
            r.cyc(due.wrapping_add(T)),
        );
        let since = r.enc.wr(m);
        r.enc.fill(&mut g.fan_out(&mut r.pio), m, to, wc);
        g.sync(&mut r.enc, m, since);
    }
}

/// The leader of the joined group motor `k` follows in.
fn group_of(g: &crate::pio_group::PioGroups, k: usize) -> Option<usize> {
    g.groups().iter().enumerate().find_map(|(i, &mask)| {
        (g.joined() & (1 << i) != 0 && mask & (1 << k) != 0).then(|| mask.trailing_zeros() as usize)
    })
}

/// Motor `k` is a joined member inverted relative to its leader (the rig's
/// motors all have DIR high forward).
fn g_flip(g: &crate::pio_group::PioGroups, k: usize) -> bool {
    group_of(g, k).is_some_and(|l| l != k) && FLIP.with(|f| f.get() & (1 << k) != 0)
}

std::thread_local!(static FLIP: core::cell::Cell<u8> = const { core::cell::Cell::new(0) });

/// Three machines: motors 1 and 2 move on their own first (their DIR
/// levels then differ from what the group needs, and motor 1's cursor is
/// moved apart), then the group
/// of all three is joined with motor 2 inverted and the leader moves
/// with a reversal; then split, and each moves on its own again. Every
/// machine keeps the pulse and DIR rules (`check_rules`, which also
/// checks each machine's steps and DIR levels against what it was given),
/// the members' rising edges after the join are the leader's to the
/// cycle (motor 2's DIR the opposite level), and a halt at any probed
/// cycle counts every machine exactly (`check_halt`: the members' records
/// are mirrored).
#[test]
fn group_members_play_the_leaders_words() {
    use crate::pio_group::{PioGroups, pio_grouping_limits};
    const GROUPS: [u8; 4] = [0b111, 0, 0, 0];
    for (seed, late) in [(0u32, 0u32), (1, 37), (2, 91)] {
        let t0 = 1_000 + seed * 7;
        let mut r: Rig<3> = Rig::new(
            t0,
            t0 + 500,
            [
                vec![seg(3.3, 0.0, 12)],
                vec![seg(-5.7, 0.0, 30)],
                vec![seg(7.2, -0.1, 25)],
            ],
        );
        r.probe = Some(211);
        let mut g = PioGroups::new(GROUPS, pio_grouping_limits(0b111, &GROUPS), 0);
        let mut now = r.run(t0, 45 + late % 7);
        // Join with every motor idle in fw-core's sense (no stream), the
        // machines still running their idle fills.
        assert!((0..3).all(|m| !r.busy(m, now)));
        FLIP.with(|f| f.set(0b100));
        let wc = r.read_and_store(now);
        // The machines' cursors apart, as after a stream that ended in
        // the last tick (filled to its window, the others to the idle
        // horizon) or a stall: motor 1 further by a few hundred cycles
        // to over a period.
        let c1 = r.enc.cursor(1).unwrap();
        r.enc
            .fill(&mut r.pio, 1, c1.wrapping_add(1_700 + 97 * late), wc);
        assert_ne!(r.enc.cursor(1), r.enc.cursor(0));
        // DIR: motor 0 high (forward last), motor 1 low, motor 2 high
        // (inverted: the group needs it low).
        assert!(r.enc.tracks[0].level && !r.enc.tracks[1].level && r.enc.tracks[2].level);
        assert_eq!(
            g.switch(&mut r.enc, &mut r.pio, true, 0, Some(0b100), wc),
            Ok(25)
        );
        let join = r.pio.cycle;
        r.segs[0].extend([seg(9.6, 0.0, 30), seg(-11.3, 0.0, 25), seg(4.1, -0.05, 20)]);
        r.next[0] = now.wrapping_add(LEAD_TICKS * T);
        for _ in 0..110 {
            group_tick(&mut r, &g, now);
            now = now.wrapping_add(T);
        }
        assert!((0..3).all(|m| !r.busy(m, now)));
        let wc = r.read_and_store(now);
        assert_eq!(g.switch(&mut r.enc, &mut r.pio, true, 0, None, wc), Ok(25));
        let split = r.pio.cycle;
        for m in 0..3 {
            r.next[m] = now.wrapping_add(LEAD_TICKS * T);
        }
        r.segs[1].push_back(seg(-6.4, 0.0, 15));
        r.segs[2].push_back(seg(8.1, 0.0, 15));
        now = r.run(now, 40);
        let _ = now;
        r.drain();
        r.check_rules();
        // Between the join and the split, the members' rising edges are
        // the leader's, motor 2's DIR the opposite level at each.
        let between = |m: usize| -> Vec<u64> {
            r.pio
                .rises(step_pin(m))
                .into_iter()
                .filter(|c| *c > join && *c < split)
                .collect()
        };
        let lead = between(0);
        assert!(lead.len() > 400, "seed {seed}: {} steps", lead.len());
        assert_eq!(between(1), lead, "seed {seed}");
        assert_eq!(between(2), lead, "seed {seed}");
        for c in &lead {
            let l = r.pio.level_at(dir_pin(0), *c);
            assert_eq!(r.pio.level_at(dir_pin(1), *c), l);
            assert_eq!(r.pio.level_at(dir_pin(2), *c), !l);
        }
        assert!(r.halts > 100, "seed {seed}");
        let st = r.enc.stats();
        assert_eq!(st.lost, 0, "seed {seed}");
    }
}

/// Join before the first arm: `switch(armed = false)` writes nothing; the
/// arm (`PioGroups::after_arm`, then each schedule's fill through the
/// fan-out, as `pio_step::Steps::prepare`) pads the members; then the
/// leader's stream plays on every member, rising edges to the cycle,
/// motor 2 inverted, the pulse rules per machine, halts exact.
#[test]
fn group_join_before_the_first_arm_pads_at_the_arm() {
    use crate::pio_group::{PioGroups, pio_grouping_limits};
    const GROUPS: [u8; 4] = [0b111, 0, 0, 0];
    let t0 = 1_000;
    let mut r: Rig<3> = Rig::new(t0, t0 + 500, [vec![], vec![], vec![]]);
    let mut g = PioGroups::new(GROUPS, pio_grouping_limits(0b111, &GROUPS), 0);
    FLIP.with(|f| f.set(0b100));
    let before: Vec<usize> = (0..3).map(|m| r.pio.sm[m].fifo.len()).collect();
    assert_eq!(
        g.switch(&mut r.enc, &mut r.pio, false, 0, Some(0b100), 0),
        Ok(25)
    );
    let after: Vec<usize> = (0..3).map(|m| r.pio.sm[m].fifo.len()).collect();
    assert_eq!(before, after, "a join not armed wrote words");
    // Re-arm as `prepare` does with groups (the rig's own arm has none).
    for m in 0..3 {
        r.pio.sm[m].enabled = false;
        assert!(r.pio.drain(m));
    }
    let now = t0.wrapping_sub(3);
    r.enc.arm([false; 3]);
    let due = r.cyc(now.wrapping_add(LEAD_TICKS * T));
    let now_c = r.cyc(now);
    g.after_arm(&mut r.enc, &mut r.pio, now_c);
    let fol = g.all_followers();
    for m in 0..3 {
        if fol & (1 << m) == 0 {
            let since = r.enc.wr(m);
            r.enc.fill(&mut g.fan_out(&mut r.pio), m, due, now_c);
            g.sync(&mut r.enc, m, since);
        }
    }
    for s in &mut r.pio.sm {
        s.enabled = true;
    }
    r.probe = Some(173);
    r.segs[0].extend([seg(9.6, 0.0, 30), seg(-11.3, 0.0, 25), seg(4.1, -0.05, 20)]);
    let mut now = t0;
    r.next[0] = now.wrapping_add(LEAD_TICKS * T);
    for _ in 0..110 {
        group_tick(&mut r, &g, now);
        now = now.wrapping_add(T);
    }
    r.drain();
    r.check_rules();
    let lead = r.pio.rises(step_pin(0));
    assert!(lead.len() > 400, "{} steps", lead.len());
    assert_eq!(r.pio.rises(step_pin(1)), lead);
    assert_eq!(r.pio.rises(step_pin(2)), lead);
    for c in &lead {
        let l = r.pio.level_at(dir_pin(0), *c);
        assert_eq!(r.pio.level_at(dir_pin(1), *c), l);
        assert_eq!(r.pio.level_at(dir_pin(2), *c), !l);
    }
    assert!(r.halts > 100);
    assert_eq!(r.enc.stats().lost, 0);
}

/// An armed join refused `Busy` (a member's FIFO reads full at the tick's
/// start): nothing written to any FIFO, the grouping unchanged; the
/// encoder's tracks unchanged apart from a re-anchor of a stalled one.
#[test]
fn group_join_refused_busy_writes_nothing() {
    use crate::pio_group::{PioGroups, pio_grouping_limits};
    const GROUPS: [u8; 4] = [0b111, 0, 0, 0];
    let t0 = 1_000;
    let mut r: Rig<3> = Rig::new(
        t0,
        t0 + 500,
        [vec![seg(3.3, 0.0, 12)], vec![seg(-5.7, 0.0, 30)], vec![]],
    );
    let mut g = PioGroups::new(GROUPS, pio_grouping_limits(0b111, &GROUPS), 0);
    let now = r.run(t0, 45);
    let wc = r.read_and_store(now);
    // Member 1's FIFO claimed full (room 0) at this tick's start.
    let mut lv: [u32; 3] = core::array::from_fn(|m| r.pio.sm[m].fifo.len() as u32);
    lv[1] = FIFO;
    r.enc.begin(lv);
    let fifos: Vec<Vec<u32>> = (0..3)
        .map(|m| r.pio.sm[m].fifo.iter().copied().collect())
        .collect();
    let tracks = r.enc.tracks;
    assert_eq!(
        g.switch(&mut r.enc, &mut r.pio, true, 0, Some(0b100), wc),
        Err(kiseki_proto::MotorGroupError::Busy)
    );
    assert_eq!(g.joined(), 0);
    let fifos2: Vec<Vec<u32>> = (0..3)
        .map(|m| r.pio.sm[m].fifo.iter().copied().collect())
        .collect();
    assert_eq!(fifos, fifos2, "a refused join wrote words");
    for m in 0..3 {
        let (a, b) = (tracks[m], r.enc.tracks[m]);
        assert_eq!(
            (a.level, a.wr, a.room, a.tags),
            (b.level, b.wr, b.room, b.tags),
            "motor {m}"
        );
    }
}
