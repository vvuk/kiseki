// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Instruction counts of the timed step output's fill and event handler
//! (`kiseki_fw_support::step_interval`) on QEMU's Cortex-M0 model
//! (`run.sh`). Each scenario sets the state up, then runs one measured
//! piece between `mark_start(id)` and `mark_end()`; the script counts the
//! instructions executed between the two and estimates Cortex-M0+ cycles
//! from them (see `run.sh`). No exception entry and exit, no peripheral
//! wait states (see `docs/motion.md`).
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

/// A counter that advances one tick per read and a port sink: volatile
/// words at fixed addresses (the bottom of RAM, far below the stack), as
/// the firmware's `Io` (TIM2 CNT, CCR1, SR, the BSRRs: one load or store
/// each at a constant address, no state in the handler's frame).
const CNT: *mut u32 = 0x2000_0000 as *mut u32;
const ARMED: *mut u32 = 0x2000_0004 as *mut u32;
const PORT: *mut u32 = 0x2000_0008 as *mut u32;

// SAFETY (bench only, never shipped; the repo rule for every `unsafe`):
// single-threaded bench without interrupts; the three words are RAM that
// nothing else uses (the stack starts 16 KiB above them), touched only
// through these volatile accesses.
#[inline(always)]
fn rd(p: *const u32) -> u32 {
    unsafe { core::ptr::read_volatile(p) }
}
#[inline(always)]
fn wr(p: *mut u32, v: u32) {
    unsafe { core::ptr::write_volatile(p, v) }
}

struct BenchIo;
impl BenchIo {
    fn cnt_set(&self, v: u32) {
        wr(CNT, v);
    }
    fn armed(&self) -> u32 {
        rd(ARMED)
    }
}
impl StepIo for BenchIo {
    #[inline(always)]
    fn now(&self) -> u32 {
        let v = rd(CNT);
        wr(CNT, v.wrapping_add(1));
        v
    }
    #[inline(always)]
    fn wait_until(&mut self, at: u32) {
        if (at.wrapping_sub(rd(CNT)) as i32) > 0 {
            wr(CNT, at);
        }
    }
    #[inline(always)]
    fn arm(&mut self, at: u32) {
        wr(ARMED, at);
        wr(PORT, 0);
    }
    #[inline(always)]
    fn disarm(&mut self) {
        wr(PORT, 0);
    }
    #[inline(always)]
    fn pend(&mut self) {
        wr(ARMED, rd(CNT));
    }
    #[inline(always)]
    fn step_word(&mut self, w: u32) {
        wr(PORT, w);
    }
    #[inline(always)]
    fn dir_word(&mut self, _p: usize, w: u32) {
        wr(PORT, w);
    }
}

const T: u32 = kiseki_fw_support::step_interval::G0_TIMED_PERIOD;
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

fn chord(d: f32, frac: u32) -> Chord {
    Chord {
        frac,
        d1: (d * 16_777_216.0) as i32,
    }
}

/// The handler at each statistics level, as the firmware's images.
#[inline(never)]
fn service<const S: u8>(
    p: &mut Player<N>,
    q: &Queues<N>,
    io: &mut BenchIo,
    sh: &SharedPlayStats,
) -> Outcome {
    p.service::<S, N, BenchIo>(q, io, sh)
}

/// The fill of one sample, as `step_timed_out` with `Filler::push`.
#[inline(never)]
fn push(f: &mut Filler<N>, q: &Queues<N>, m: usize, steps: i32, c: Chord, at: u32) -> bool {
    f.push(q, m, steps, c, at)
}

/// The tick's end with the arm owed (`TimedOut::tick_end`).
#[inline(never)]
fn tick_end(f: &mut Filler<N>, q: &Queues<N>, io: &mut BenchIo) {
    if let Some(a) = f.tick_end(q) {
        q.arm_idle(io, a);
    }
}

struct Rig {
    q: Queues<N>,
    f: Filler<N>,
    p: Player<N>,
    sh: SharedPlayStats,
    io: BenchIo,
}

fn rig() -> Rig {
    Rig {
        q: Queues::new(),
        f: Filler::new(T, TIMING).unwrap_or_else(|| all_done()),
        p: Player::new(bits(), TIMING),
        sh: SharedPlayStats::new(),
        io: {
            wr(CNT, 0);
            wr(ARMED, 0);
            BenchIo
        },
    }
}

impl Rig {
    /// Enter the handler at its armed instant (`lag` ticks late).
    fn enter<const S: u8>(&mut self, lag: u32) -> Outcome {
        self.io.cnt_set(self.io.armed().wrapping_add(lag));
        service::<S>(&mut self.p, &self.q, &mut self.io, &self.sh)
    }
    fn measured<const S: u8>(&mut self, id: u32) {
        self.io.cnt_set(self.io.armed().wrapping_add(2));
        mark_start(id);
        black_box(service::<S>(
            &mut self.p,
            black_box(&self.q),
            &mut self.io,
            &self.sh,
        ));
        mark_end();
    }
    /// Push `steps` for `motors` motors at window `k`, then the tick end.
    fn fill(&mut self, motors: usize, steps: i32, d: f32, phase: u32, k: u32) {
        for m in 0..motors {
            let c = chord(
                d,
                0x0040_0000u32.wrapping_add((m as u32).wrapping_mul(phase)),
            );
            push(&mut self.f, &self.q, m, steps, c, k * T);
        }
        tick_end(&mut self.f, &self.q, &mut self.io);
    }
}

/// Fill: `motors` motors with `steps` steps each, one tick, after warm-up
/// ticks at the same speed (`dd`: the speed changes by that each tick).
fn run_fill(id: u32, motors: usize, steps: i32, d: f32, dd: f32) {
    let mut r = rig();
    let mut at = 2 * T;
    for k in 0..3 {
        for m in 0..motors {
            push(
                &mut r.f,
                &r.q,
                m,
                steps,
                chord(d + dd * k as f32, 0x40_0000),
                at,
            );
        }
        let _ = r.p.drop_all(&r.q);
        at += T;
    }
    let c = black_box(chord(d + dd * 3.0, 0x40_0000));
    mark_start(id);
    for m in 0..motors {
        black_box(push(&mut r.f, black_box(&r.q), m, steps, c, at));
    }
    mark_end();
    mark_start(id + 1);
    tick_end(&mut r.f, black_box(&r.q), &mut r.io);
    mark_end();
}

/// Handler scenarios at statistics level `S` (ids from `base`).
fn run_handler<const S: u8>(base: u32) {
    // 1: one motor, sparse (one step per entry, 0.1 step per tick): the
    // entry armed by the fill for the idle motor takes the queue entry
    // (kick) and steps.
    let mut r = rig();
    r.fill(1, 1, 0.1, 0, 2);
    r.enter::<S>(0); // DIR (first entry: direction unknown)
    r.enter::<S>(0); // the step; idle
    r.fill(1, 1, 0.1, 0, 12);
    r.measured::<S>(base + 1);
    // 2: one motor, an isolated step inside an entry (3 steps per tick).
    let mut r = rig();
    r.fill(1, 3, 2.9, 0, 2);
    r.fill(1, 3, 2.9, 0, 3);
    r.enter::<S>(0); // DIR and step 1 (within `near` of it)
    r.measured::<S>(base + 2); // step 2: same entry
    // 3: the entry's last step, the next entry taken from the queue.
    r.measured::<S>(base + 3);
    // 4: a DIR write (reversal): its own entry.
    let mut r = rig();
    r.fill(1, 1, 0.9, 0, 2);
    r.enter::<S>(0);
    r.enter::<S>(0);
    r.fill(1, -1, -0.9, 0, 3);
    r.measured::<S>(base + 4);
    // 5: two motors in phase: one write for both.
    let mut r = rig();
    r.fill(2, 3, 2.9, 0, 2);
    r.fill(2, 3, 2.9, 0, 3);
    r.enter::<S>(0);
    r.enter::<S>(0);
    r.measured::<S>(base + 5);
    // 6: four motors in phase.
    let mut r = rig();
    r.fill(4, 3, 2.9, 0, 2);
    r.fill(4, 3, 2.9, 0, 3);
    r.enter::<S>(0);
    r.enter::<S>(0);
    r.measured::<S>(base + 6);
    // 7: four motors out of phase: one step, next armed.
    let mut r = rig();
    r.fill(4, 3, 2.9, 0x0030_0000, 2);
    r.fill(4, 3, 2.9, 0x0030_0000, 3);
    for _ in 0..6 {
        r.enter::<S>(0);
    }
    r.measured::<S>(base + 7);
}

#[unsafe(no_mangle)]
pub extern "C" fn reset() -> ! {
    run_fill(1, 1, 1, 0.5, 0.0);
    run_fill(3, 1, 3, 2.7, 0.2);
    run_fill(5, 4, 3, 2.7, 0.002);
    run_handler::<STATS_BUSY>(10);
    run_handler::<STATS_LEAN>(20);
    run_handler::<STATS_FULL>(30);
    all_done()
}
