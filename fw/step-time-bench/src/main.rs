// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Instruction counts of the timed step output's fill and event handler
//! (`kiseki_fw_support::step_interval`) on QEMU's Cortex-M0 model
//! (`run.sh`). Each scenario sets the state up, then runs one measured
//! piece between `mark_start(id)` and `mark_end()`; the script counts the
//! instructions executed between the two. Not cycles: no wait states, no
//! bus timing, no exception entry and exit (see `docs/motion.md`).
#![no_std]
#![no_main]

use core::hint::black_box;
use kiseki_fw_support::step_interval::*;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        black_box(());
    }
}

/// The two words of a Cortex-M vector table QEMU needs.
#[repr(C)]
pub struct Vectors {
    sp: u32,
    reset: extern "C" fn() -> !,
}

// SAFETY: (bench only, never shipped; repo rule for every `unsafe`)
// `link_section` puts the table where `link.x` expects QEMU's reset
// vectors; `no_mangle` keeps the symbol for the linker script. No symbol
// of the same name exists in this image (no runtime crate).
#[unsafe(link_section = ".vectors")]
#[unsafe(no_mangle)]
pub static VECTORS: Vectors = Vectors {
    sp: 0x2000_4000,
    reset,
};

// SAFETY (this and the other `no_mangle` functions below): plain marker
// functions with C names that `run.sh` finds with `llvm-nm`; nothing else
// in the image defines these names.
#[inline(never)]
#[unsafe(no_mangle)]
pub extern "C" fn mark_start(id: u32) {
    black_box(id);
}

#[inline(never)]
#[unsafe(no_mangle)]
pub extern "C" fn mark_end() {
    black_box(());
}

#[inline(never)]
#[unsafe(no_mangle)]
pub extern "C" fn all_done() -> ! {
    loop {
        black_box(());
    }
}

/// A counter that advances one tick per read and a port sink (one
/// context: plain load and store), as the firmware's `Io` costs.
struct BenchIo {
    cnt: core::cell::Cell<u32>,
    armed: u32,
    port: u32,
}
impl StepIo for BenchIo {
    #[inline(always)]
    fn now(&self) -> u32 {
        let v = self.cnt.get();
        self.cnt.set(v.wrapping_add(1));
        v
    }
    #[inline(always)]
    fn wait_until(&mut self, at: u32) {
        if (at.wrapping_sub(self.cnt.get()) as i32) > 0 {
            self.cnt.set(at);
        }
    }
    #[inline(always)]
    fn arm(&mut self, at: u32) {
        self.armed = black_box(at);
    }
    #[inline(always)]
    fn disarm(&mut self) {
        self.port = black_box(0);
    }
    #[inline(always)]
    fn pend(&mut self) {
        self.armed = self.cnt.get();
    }
    #[inline(always)]
    fn step_word(&mut self, w: u32) {
        self.port = black_box(w);
    }
    #[inline(always)]
    fn dir_word(&mut self, _p: usize, w: u32) {
        self.port = black_box(w);
    }
}

const T: u32 = 800;
const N: usize = 4;
const TIMING: PlayTiming = PlayTiming::for_tick(8_000_000);

fn bits() -> [MotorBits; N] {
    core::array::from_fn(|i| MotorBits {
        step: 1 << i,
        dir_port: 0,
        dir_fwd: 1 << (4 + i),
        dir_rev: 1 << (20 + i),
    })
}

fn chord(d: f32) -> Chord {
    Chord {
        frac: 0x0040_0000,
        d1: (d * 16_777_216.0) as i32,
    }
}

/// The handler, as the firmware's normal image (no statistics but busy).
#[inline(never)]
fn service(p: &mut Player<N>, q: &Queues<N>, io: &mut BenchIo, sh: &SharedPlayStats) -> Outcome {
    p.service::<false, N, BenchIo>(q, io, sh)
}

/// The fill of one sample, as `step_timed_out` with `Filler::push`.
#[inline(never)]
fn push(f: &mut Filler<N>, q: &Queues<N>, m: usize, steps: i32, c: Chord, at: u32) -> bool {
    f.push(q, m, steps, c, at)
}

/// Fill: `motors` motors with `steps` steps each, one tick, after warm-up
/// ticks at the same speed (`dd`: the speed changes by that each tick).
fn run_fill(id: u32, motors: usize, steps: i32, d: f32, dd: f32) {
    let q: Queues<N> = Queues::new();
    let mut f: Filler<N> = Filler::new(T).unwrap_or_else(|| all_done());
    let mut p = Player::new(bits(), TIMING);
    let sh = SharedPlayStats::new();
    let mut io = BenchIo {
        cnt: core::cell::Cell::new(0),
        armed: 0,
        port: 0,
    };
    let mut at = 2 * T;
    for k in 0..3 {
        for m in 0..motors {
            push(&mut f, &q, m, steps, chord(d + dd * k as f32), at);
        }
        // Drain so the queues never fill.
        let _ = p.drop_all(&q);
        at += T;
    }
    let c = black_box(chord(d + dd * 3.0));
    mark_start(id);
    for m in 0..motors {
        black_box(push(&mut f, black_box(&q), m, steps, c, at));
    }
    mark_end();
    black_box(service(&mut p, &q, &mut io, &sh));
}

/// Handler scenarios on `motors` active motors with `steps` per entry.
fn run_handler(id: u32, motors: usize, steps: i32, d: f32, phase: u32) {
    let q: Queues<N> = Queues::new();
    let mut f: Filler<N> = Filler::new(T).unwrap_or_else(|| all_done());
    let mut p = Player::new(bits(), TIMING);
    let sh = SharedPlayStats::new();
    let mut io = BenchIo {
        cnt: core::cell::Cell::new(0),
        armed: 0,
        port: 0,
    };
    for m in 0..motors {
        let c = Chord {
            frac: (m as u32).wrapping_mul(phase),
            ..chord(d)
        };
        push(&mut f, &q, m, steps, c, 2 * T);
        push(&mut f, &q, m, steps, c, 3 * T);
        push(&mut f, &q, m, steps, c, 4 * T);
    }
    // The pend run: takes the first entries, arms the earliest (DIR
    // first: every motor's direction is unknown).
    io.cnt.set(100);
    mark_start(id);
    black_box(service(&mut p, black_box(&q), &mut io, &sh));
    mark_end();
    // Play the DIR writes and the first step of every motor.
    for _ in 0..8 {
        io.cnt.set(io.armed);
        black_box(service(&mut p, &q, &mut io, &sh));
        if p.active() != 0 && (io.armed.wrapping_sub(2 * T + 2 * T / 3) as i32) >= 0 {
            break;
        }
    }
    io.cnt.set(io.armed);
    // One compare entry at a step's instant: the pulse(s), the advance,
    // the next instant armed.
    mark_start(id + 1);
    black_box(service(&mut p, black_box(&q), &mut io, &sh));
    mark_end();
    // Late by a whole tick: the entry plays what is due back to back up
    // to its cap.
    let a = io.armed;
    io.cnt.set(a.wrapping_add(T));
    mark_start(id + 2);
    black_box(service(&mut p, black_box(&q), &mut io, &sh));
    mark_end();
}

#[unsafe(no_mangle)]
pub extern "C" fn reset() -> ! {
    // Fill.
    run_fill(1, 1, 1, 0.5, 0.0);
    run_fill(2, 1, 3, 2.7, 0.0);
    run_fill(3, 1, 3, 2.7, 0.002);
    run_fill(4, 1, 3, 2.7, 0.2);
    run_fill(5, 4, 3, 2.7, 0.002);
    // Handler: one motor, 4 motors out of phase, 4 motors in phase.
    run_handler(10, 1, 3, 3.0, 0);
    run_handler(20, 4, 3, 3.0, 0x0033_0000);
    run_handler(30, 4, 3, 3.0, 0);
    all_done()
}
