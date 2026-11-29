// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `tick-in-ram` (board build option, DECIDED 2026-11-29, default on for
//! the STM32G0): copy the motion tick's code from its load image in flash
//! to SRAM and verify it, before the tick starts. `build.rs` places it:
//! the `.kiseki_ramtext` output section (`RAMTEXT_FUNCTIONS`: `SysTick`,
//! `Device::fast_path_busy` and the per-tick callees), VMA at the start of
//! RAM, load image right after the vector table. The G0 runs SRAM code
//! with no wait states; flash has 2 at 64 MHz.
//!
//! The one `unsafe` item is the copy (`docs/decisions.md`): a word copy
//! between linker symbols, first thing in `main`, before SysTick is
//! started and before anything can call the code. A copy that does not
//! read back as its image is a boot check failure: the device runs locked
//! out with its link up and the motion tick is never started (the
//! SysTick vector points into this RAM), so nothing jumps into it.

use kiseki_fw_support::boot_check::Fail;

#[allow(unsafe_code)]
unsafe extern "C" {
    static __sramtext: u32;
    static __eramtext: u32;
    static __siramtext: u32;
}

/// Copy the tick code into RAM and read it back. Call once, before the
/// motion tick starts; `Err`: do not start it.
#[allow(unsafe_code)]
pub fn init() -> Result<(), Fail> {
    // SAFETY: the symbols bound a 4-aligned RAM range (VMA, at the start
    // of RAM, holding only `.kiseki_ramtext`) and its load image in flash
    // (build.rs, ASSERTed placement); nothing executes or references the
    // RAM range before this returns (SysTick, its only entry, is started
    // later and only after a successful return), so writing it cannot
    // race any use; reads of the load image are reads of flash.
    let first_bad = unsafe {
        let dst = core::ptr::addr_of!(__sramtext) as *mut u32;
        let end = core::ptr::addr_of!(__eramtext);
        let src = core::ptr::addr_of!(__siramtext);
        let n = (end as usize).saturating_sub(dst as usize) / 4;
        for i in 0..n {
            core::ptr::write_volatile(dst.add(i), core::ptr::read_volatile(src.add(i)));
        }
        (0..n)
            .find(|&i| core::ptr::read_volatile(dst.add(i)) != core::ptr::read_volatile(src.add(i)))
    };
    // The copied bytes are instructions: complete the writes before any
    // fetch from there.
    cortex_m::asm::dsb();
    cortex_m::asm::isb();
    #[cfg(feature = "boot-ramtext-test")]
    let first_bad = first_bad.or(Some(0));
    match first_bad {
        None => Ok(()),
        Some(i) => Err(Fail::new(
            kiseki_proto::boot_check::RAM_CODE,
            i as u32,
            "motion tick code in SRAM does not match its flash image: no motion tick",
        )),
    }
}

/// Bytes of tick code run from RAM.
pub fn bytes() -> usize {
    // Addresses of linker symbols only, never dereferenced.
    (core::ptr::addr_of!(__eramtext) as usize)
        .saturating_sub(core::ptr::addr_of!(__sramtext) as usize)
}
