// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Instruction counts of the timed step fill and player on QEMU's
//! Cortex-M0 model (`run.sh`). Every scenario runs a few warm-up motion
//! ticks with the same samples (reciprocals settled, tracks realistic),
//! then one measured tick between `mark_start(id)` and `mark_end()`; the
//! script counts the instructions executed between the two. Not cycles:
//! no wait states, no bus timing (see `docs/motion.md`).
#![no_std]
#![no_main]

use core::hint::black_box;
use kiseki_fw_support::step_time::*;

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

/// As the firmware: S = 100 slots of 8 device ticks (10 kHz at 8 MHz),
/// 32 tail rounds, two DIR ports, eight frames.
type Tab = Table<8, 100, 32, 2>;
const T: u32 = 800;
const MOTORS: usize = 4;

fn bits() -> [MotorBits; MOTORS] {
    let mut b = [MotorBits::default(); MOTORS];
    for (i, x) in b.iter_mut().enumerate() {
        *x = MotorBits {
            step: 1 << i,
            dir_port: (i & 1) as u8,
            dir_fwd: 1 << (16 + 8 + i),
            dir_rev: 1 << (8 + i),
        };
    }
    b
}

/// One scenario: `motors` motors with `steps` steps each per tick (0:
/// none), stream phases spread over the tick, `accel`: the speed changes
/// a little every tick (Newton/kept reciprocal) instead of constant.
#[derive(Clone, Copy)]
struct Scen {
    id: u32,
    motors: usize,
    steps: i32,
    accel: bool,
    budget: u16,
}

/// Plays every sealed frame that has started by `now` (unmeasured).
fn play(p: &mut Player, t: &Tab, now: u32) {
    while let Some(s) = t.sealed_start(p.frame()) {
        if (now.wrapping_sub(s) as i32) < 0 {
            break;
        }
        if p.begin(t, s).is_none() {
            break;
        }
        while let Some(e) = p.next(t) {
            black_box(e);
        }
        while let Some(w) = p.tail(t) {
            black_box(w);
        }
        p.end(t);
    }
}

fn run(sc: Scen, table: &Tab) {
    let grid = Grid {
        budget: sc.budget,
        ..Grid::G0_10KHZ
    };
    let Some(mut f) = Filler::<MOTORS>::new(grid, bits(), 0) else {
        return;
    };
    let mut p = Player::new(0, grid.slot_ticks);
    let mut jobs = [Job::default(); MOTORS * 2];
    let mut frac = [0u32; MOTORS];
    const WARM: u32 = 6;
    for k in 0..=WARM {
        let now = k * T;
        let mut n = 0;
        for m in 0..sc.motors {
            if sc.steps == 0 {
                break;
            }
            // `steps` per tick plus a little: the fraction walks.
            let extra = if sc.accel { 3000 * k as i32 } else { 0 };
            let d1 = (sc.steps << 24) + (1 << 18) + extra;
            jobs[n] = Job {
                motor: m as u8,
                steps: sc.steps,
                chord: Chord { frac: frac[m], d1 },
                at: now + 2 * T + 97 * m as u32 + 13,
            };
            frac[m] = (frac[m].wrapping_add(d1 as u32)) & 0x00FF_FFFF;
            n += 1;
        }
        if k == WARM {
            mark_start(sc.id);
        }
        f.fill(table, black_box(&jobs[..n]), now);
        f.seal(table, now + 2 * T, now);
        if k == WARM {
            mark_end();
        }
        play(&mut p, table, now + T);
    }
    black_box(&f);
}

/// The player: `begin`, every event of a frame with `events` events, `end`.
fn run_player(id: u32, motors: usize, steps: i32, table: &Tab) {
    let grid = Grid {
        budget: u16::MAX,
        ..Grid::G0_10KHZ
    };
    let Some(mut f) = Filler::<MOTORS>::new(grid, bits(), 0) else {
        return;
    };
    let mut p = Player::new(0, grid.slot_ticks);
    let mut jobs = [Job::default(); MOTORS];
    for (m, j) in jobs.iter_mut().enumerate().take(motors) {
        *j = Job {
            motor: m as u8,
            steps,
            chord: Chord {
                frac: 0,
                d1: (steps << 24) + 7,
            },
            // Frame 2, aligned: every step of the sample in that frame.
            at: 2 * T,
        };
    }
    f.fill(table, &jobs[..motors], 0);
    f.seal(table, 4 * T, 0);
    play(&mut p, table, T);
    mark_start(id);
    if let Some(fs) = p.begin(table, 2 * T) {
        black_box(fs);
        while let Some(e) = p.next(table) {
            black_box(e);
        }
        p.end(table);
    }
    mark_end();
    black_box(&f);
}

/// A counter that advances one tick per read and a port sink, for
/// `step_play::Events::service` (one context: plain load and store).
struct BenchIo {
    cnt: core::cell::Cell<u32>,
    armed: u32,
    port: u32,
}
impl kiseki_fw_support::step_play::EventIo for BenchIo {
    #[inline(always)]
    fn now(&self) -> u32 {
        let v = self.cnt.get();
        self.cnt.set(v.wrapping_add(1));
        v
    }
    #[inline(always)]
    fn arm(&mut self, at: u32) {
        self.armed = at;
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

/// The event handler body (`step_play::Events::service`, without the
/// bench statistics, as the firmware's normal image): one motor's frame
/// of `steps` evenly spread steps. Measured: (a) `id`: one entry at an
/// event's instant that plays it and arms the next (the steady state);
/// (b) `id + 1`: one entry after the frame's end, playing every
/// remaining event back to back and ending the frame.
#[inline(never)]
fn run_handler(id: u32, steps: i32, table: &Tab) {
    use kiseki_fw_support::step_play::{Events, PlayTiming, SharedPlayStats};
    let grid = Grid {
        budget: u16::MAX,
        ..Grid::G0_10KHZ
    };
    let Some(mut f) = Filler::<MOTORS>::new(grid, bits(), 0) else {
        return;
    };
    let shared = SharedPlayStats::new();
    let mut ev = Events::new(grid.slot_ticks, T, PlayTiming::for_tick(8_000_000));
    let jobs = [Job {
        motor: 0,
        steps,
        chord: Chord {
            frac: 0,
            d1: (steps << 24) + 7,
        },
        at: 2 * T,
    }];
    f.fill(table, &jobs, 0);
    f.seal(table, 4 * T, 0);
    let mut io = BenchIo {
        cnt: core::cell::Cell::new(T + T / 2),
        armed: 0,
        port: 0,
    };
    // Frames 0 and 1 are empty: play them, arm frame 2's start; then
    // frame 2's start (its first event armed).
    let _ = ev.service::<false, 8, 100, 32, 2, _>(table, &mut io, &shared);
    io.cnt.set(io.armed);
    let _ = ev.service::<false, 8, 100, 32, 2, _>(table, &mut io, &shared);
    io.cnt.set(io.armed);
    mark_start(id);
    let _ = black_box(ev.service::<false, 8, 100, 32, 2, _>(table, &mut io, &shared));
    mark_end();
    // The rest of the frame, late (after the frame's end).
    io.cnt.set(3 * T + 1);
    mark_start(id + 1);
    let _ = black_box(ev.service::<false, 8, 100, 32, 2, _>(table, &mut io, &shared));
    mark_end();
    black_box(io.port);
    black_box(&f);
}

/// The idle path: `id`: one entry that passes three idle frames, begins
/// the fourth (one event, far ahead) and arms it; `id + 1`: one entry
/// that finds the next frame not sealed (waiting).
#[inline(never)]
fn run_idle(id: u32, table: &Tab) {
    use kiseki_fw_support::step_play::{Events, PlayTiming, SharedPlayStats};
    let grid = Grid {
        budget: u16::MAX,
        ..Grid::G0_10KHZ
    };
    let Some(mut f) = Filler::<MOTORS>::new(grid, bits(), 0) else {
        return;
    };
    let shared = SharedPlayStats::new();
    let mut ev = Events::new(grid.slot_ticks, T, PlayTiming::for_tick(8_000_000));
    let jobs = [Job {
        motor: 0,
        steps: 1,
        chord: Chord {
            frac: 0,
            d1: (1 << 24) + 7,
        },
        at: 3 * T,
    }];
    f.fill(table, &jobs, 0);
    f.seal(table, 5 * T, 0);
    let mut io = BenchIo {
        cnt: core::cell::Cell::new(10),
        armed: 0,
        port: 0,
    };
    mark_start(id);
    let _ = black_box(ev.service::<false, 8, 100, 32, 2, _>(table, &mut io, &shared));
    mark_end();
    // Play frame 3's event and its end; frame 5 is not sealed.
    io.cnt.set(5 * T + 1);
    let _ = ev.service::<false, 8, 100, 32, 2, _>(table, &mut io, &shared);
    let _ = ev.service::<false, 8, 100, 32, 2, _>(table, &mut io, &shared);
    mark_start(id + 1);
    let _ = black_box(ev.service::<false, 8, 100, 32, 2, _>(table, &mut io, &shared));
    mark_end();
    black_box(io.port);
    black_box(&f);
}

// SAFETY: the reset handler named by `VECTORS`; see `mark_start`.
#[unsafe(no_mangle)]
pub extern "C" fn reset() -> ! {
    let s = |id, motors, steps| Scen {
        id,
        motors,
        steps,
        accel: false,
        budget: 30,
    };
    let scens = [
        s(1, 4, 0), // no motor steps: empty fill + seal
        s(2, 1, 1),
        s(3, 2, 1),
        s(4, 3, 1),
        s(5, 4, 1),
        s(6, 1, 2),
        s(7, 1, 4),
        s(8, 1, 8),
        s(9, 3, 2), // typical: 3 motors, 6 steps
        Scen {
            accel: true,
            ..s(10, 3, 2)
        },
        s(11, 4, 10), // over budget
        s(12, 4, 20),
        s(13, 4, 30),
        Scen {
            budget: u16::MAX,
            ..s(14, 4, 10)
        },
        // The G0's budget (3 events per frame): at the advertised 4 steps
        // per tick, and a reversal-sized frame (2L + 2).
        Scen {
            budget: 3,
            ..s(15, 4, 4)
        },
        Scen {
            budget: 3,
            ..s(16, 4, 10)
        },
        // A larger budget at 12 steps per tick (the target).
        Scen {
            budget: 10,
            ..s(17, 4, 12)
        },
        Scen {
            budget: 10,
            ..s(18, 1, 12)
        },
    ];
    for sc in scens {
        let table = Tab::new();
        run(sc, black_box(&table));
    }
    for (id, motors, steps) in [(20, 1, 1), (21, 4, 4)] {
        let table = Tab::new();
        run_player(id, motors, steps, black_box(&table));
    }
    for (id, steps) in [(30, 4), (32, 17)] {
        let table = Tab::new();
        run_handler(id, steps, black_box(&table));
    }
    {
        let table = Tab::new();
        run_idle(34, black_box(&table));
    }
    all_done()
}
