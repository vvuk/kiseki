// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `tick-in-ram` (bench experiment, ksk-t9n3): copy the motion tick's code
//! from its load image in flash to SRAM (`build.rs` places it: the
//! `.kiseki_ramtext` output section, `SysTick`, `Device::fast_path_busy`
//! and the per-tick callees). The G0 runs SRAM code with no wait states;
//! flash has 2 at 64 MHz.
//!
//! `unsafe` here, allowed by the coordinator for this experiment only: a
//! word copy between linker symbols, before anything can run the code
//! (first statement of `main`; SysTick is not started yet). Not in any
//! normal image.

#[allow(unsafe_code)]
unsafe extern "C" {
    static __sramtext: u32;
    static __eramtext: u32;
    static __siramtext: u32;
}

/// Copy the tick code into RAM. Call once, before the motion tick starts.
#[allow(unsafe_code)]
pub fn init() {
    // SAFETY: the symbols bound a 4-aligned RAM range (VMA) and its load
    // image in a flash region of its own (build.rs); nothing executes or
    // references the RAM range before this returns, and nothing else is
    // placed in it.
    unsafe {
        let dst = core::ptr::addr_of!(__sramtext) as *mut u32;
        let end = core::ptr::addr_of!(__eramtext) as *const u32;
        let src = core::ptr::addr_of!(__siramtext);
        let n = (end as usize - dst as usize) / 4;
        for i in 0..n {
            core::ptr::write_volatile(dst.add(i), core::ptr::read_volatile(src.add(i)));
        }
    }
    // The copied bytes are instructions: complete the writes before any
    // fetch from there.
    cortex_m::asm::dsb();
    cortex_m::asm::isb();
}

/// Bytes of tick code run from RAM.
#[allow(unsafe_code)]
pub fn bytes() -> usize {
    // SAFETY: addresses of linker symbols only, never dereferenced.
    unsafe { core::ptr::addr_of!(__eramtext) as usize - core::ptr::addr_of!(__sramtext) as usize }
}
