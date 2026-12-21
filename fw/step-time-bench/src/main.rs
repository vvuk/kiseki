// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Instruction counts of the precise outputs' shared fill
//! (`kiseki_fw_support::step_interval::Filler::entry`) on QEMU's Cortex-M0
//! model (`run.sh`). Each scenario sets the state up, then runs one measured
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

const T: u32 = kiseki_fw_support::step_interval::G0_RING_PERIOD;
const N: usize = 4;

fn chord(d: f32, frac: u32) -> Chord {
    Chord {
        frac,
        d1: (d * 16_777_216.0) as i32,
    }
}

/// The fill of one sample, as the ring's `Merger::stage` calls it.
#[inline(never)]
fn entry(f: &mut Filler<N>, m: usize, steps: i32, c: Chord, at: u32) -> Option<Entry> {
    f.entry(m, steps, c, at)
}

/// Fill: `motors` motors with `steps` steps each, one tick, after warm-up
/// ticks at the same speed (`dd`: the speed changes by that each tick).
fn run_fill(id: u32, motors: usize, steps: i32, d: f32, dd: f32) {
    let mut f: Filler<N> = Filler::new(T).unwrap_or_else(|| all_done());
    let mut at = 2 * T;
    for k in 0..3 {
        for m in 0..motors {
            black_box(entry(
                &mut f,
                m,
                steps,
                chord(d + dd * k as f32, 0x40_0000),
                at,
            ));
        }
        at += T;
    }
    let c = black_box(chord(d + dd * 3.0, 0x40_0000));
    mark_start(id);
    for m in 0..motors {
        black_box(entry(&mut f, m, steps, c, at));
    }
    mark_end();
}

#[unsafe(no_mangle)]
pub extern "C" fn reset() -> ! {
    run_fill(1, 1, 1, 0.5, 0.0);
    run_fill(3, 1, 3, 2.7, 0.2);
    run_fill(5, 4, 3, 2.7, 0.002);
    all_done()
}
