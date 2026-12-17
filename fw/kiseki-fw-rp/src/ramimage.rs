// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The first instructions of the image: safe pin levels, then the whole
//! image copied into SRAM (`docs/rp2040.md`, "Image in SRAM").
//!
//! cortex-m-rt's `Reset` (flash) calls `__pre_init` before it initialises
//! `.bss` and `.data`. embassy-rp defines a `__pre_init` of its own (Rust,
//! in `.text`, so it would run from the SRAM copy before the copy exists);
//! the link (`--wrap=__pre_init`, build.rs) points `Reset`'s call at
//! `__wrap___pre_init` below instead, which does embassy-rp's work itself
//! (step 0) and leaves embassy-rp's function unreferenced. It lives in
//! `.kiseki_boot`, which stays in flash (build.rs `ram_image_sections`); it
//! is assembly so that it calls nothing in `.text` (not copied yet: a
//! compiler intrinsic such as `memcpy` would jump into an empty SRAM). In
//! order:
//!
//! W. The watchdog stopped (WATCHDOG CTRL.ENABLE cleared through the atomic
//!    clear alias; RP2040 datasheet 4.7.6, Table 567, printed p. 523, and
//!    2.1.2, printed pp. 17-18), the first store. The watchdog block is
//!    reset only by `rst_n_run` (DS 4.7.1, printed p. 520), so a watchdog
//!    a previous image armed may still count here, with its tick scaled for
//!    a crystal the ring oscillator is not: the copy below (about a second,
//!    `docs/rp2040.md` "Image in SRAM") could then be cut short by it on
//!    every boot. `main` arms it again (`status::start_watchdog`).
//! 0. SIO and core 1 reset through the PSM with core 0 forced on, as
//!    embassy-rp 0.10.0's `pre_init` (`lib.rs`) does: SIO survives a core
//!    reset, and a hardware spinlock left taken would hang the next boot.
//!    Each write waits until it reads back (bounded).
//! 1. IO_BANK0 and PADS_BANK0 out of reset (RESETS RESET bits 5 and 8
//!    through the atomic clear alias, RP2040 datasheet 2.1.2 and 2.14.3,
//!    Table 202, printed p. 172; waited for in RESET_DONE, at most a bounded
//!    number of reads).
//! 2. The safe levels (`board::SAFE_HIGH`, `board::SAFE_LOW`): SIO
//!    `GPIO_OUT_SET`/`GPIO_OUT_CLR`, then `GPIO_OE_SET` for those pins
//!    (DS 2.3.1.7, Table 17, printed p. 40), then FUNCSEL 5 (SIO) in each
//!    pin's `GPIOn_CTRL` (DS 2.19.6.1, Table 286, printed pp. 240-241): from
//!    here each pin drives its level. Until here the pads are in their
//!    reset state (input, pull-down; DS 2.19.6.3, Table 346).
//! 3. `.kiseki_ram` (every `.text` and `.rodata`) copied word by word from
//!    its load image in flash and read back.
//! 4. The vector table copied to `.kiseki_vectors` and read back, then VTOR
//!    pointed at the copy, so an exception entry reads no flash either.
//!
//! A read-back that differs leaves nothing trustworthy to run (every
//! function is in the copy): `__pre_init` then masks interrupts and stays
//! in a loop in flash with the pins at their safe levels, the watchdog
//! stopped (step W), no link. Power-cycling retries.
//!
//! The stack is below the image (build.rs `ram_image_sections`): the
//! initial SP is the start of `.kiseki_ram`, and the 16 bytes pushed here
//! are below everything the copy writes.
//!
//! `embassy_rp::init` later resets IO_BANK0 and PADS_BANK0 once more
//! (embassy-rp 0.10.0 `clocks.rs`: every block but QSPI, the PLLs, USB and
//! SYSCFG): the pads are in their reset state again for that window, and
//! [`crate::safe::after_init`] selects SIO on the safe pins again (the SIO
//! output and enable values survive: SIO is not in RESETS).
//!
//! The `unsafe` items are the `global_asm!` and the `extern` block of its
//! linker symbols (`docs/decisions.md`,
//! `unsafe` register).

/// WATCHDOG CTRL through its atomic clear alias (base 0x4005_8000, CTRL at
/// 0, clear alias + 0x3000; DS 2.2.2, 4.7.6 and 2.1.2).
const WATCHDOG_CTRL_CLR: u32 = 0x4005_8000 + 0x3000;
/// WATCHDOG CTRL.ENABLE (bit 30; DS Table 567, printed p. 523).
const WATCHDOG_ENABLE: u32 = 1 << 30;
/// RESETS: atomic clear alias of RESET (base 0x4000_C000 + 0x3000).
const RESETS_RESET_CLR: u32 = 0x4000_C000 + 0x3000;
/// RESETS: RESET_DONE.
const RESETS_RESET_DONE: u32 = 0x4000_C008;
/// IO_BANK0 (bit 5) and PADS_BANK0 (bit 8).
const BANK0_BITS: u32 = (1 << 5) | (1 << 8);
/// RESET_DONE reads before going on regardless (the bits come up within a
/// few cycles; the cap only keeps the boot bounded).
const RESET_SPIN: u32 = 10_000;
/// SIO base (DS 2.3.1.7).
const SIO_BASE: u32 = 0xD000_0000;
/// IO_BANK0 `GPIO0_CTRL` (base 0x4001_4000 + 4; `GPIOn_CTRL` at + 8n).
const IO_GPIO0_CTRL: u32 = 0x4001_4004;
/// SCB VTOR.
const SCB_VTOR: u32 = 0xE000_ED08;
/// PSM FRCE_ON and FRCE_OFF (base 0x4001_0000; DS 2.13.5, Tables 197-199,
/// printed pp. 166-167).
const PSM_FRCE_ON: u32 = 0x4001_0000;
const PSM_FRCE_OFF: u32 = 0x4001_0004;
/// PSM bits: PROC0 (15); SIO (14) and PROC1 (16).
const PSM_PROC0: u32 = 1 << 15;
const PSM_SIO_PROC1: u32 = (1 << 14) | (1 << 16);

// SAFETY: defines `__wrap___pre_init`, which `Reset` calls in place of
// `__pre_init` (`--wrap`, build.rs), once, before RAM is initialised, with a valid
// stack (the initial SP from the vector table, the top of the stack region
// at the start of RAM, below every region written here: build.rs ASSERTs
// that the image copy starts right above it). It writes only: WATCHDOG
// CTRL.ENABLE (cleared), PSM FRCE_ON/FRCE_OFF
// (SIO and core 1 reset, core 0 held on, both cleared again), RESETS (two blocks out
// of reset), SIO output and output-enable masks and IO_BANK0 FUNCSEL for the
// safe pins, the `.kiseki_ram` and `.kiseki_vectors` regions (linker
// symbols, word aligned, in RAM, nothing uses them before this returns) and
// VTOR (to a 256-byte aligned full copy of the vector table). It reads the
// load images in flash. It saves and restores r4-r6 and returns normally,
// or never returns (a read-back mismatch). No Rust code runs inside it.
#[allow(unsafe_code)]
mod pre_init {
    core::arch::global_asm!(
        ".section .kiseki_boot, \"ax\"",
        ".global __wrap___pre_init",
        ".type __wrap___pre_init, %function",
        ".thumb_func",
        "__wrap___pre_init:",
        // W. The watchdog stopped, before anything else (r0, r1 are free).
        "    ldr r0, ={wd_clr}",
        "    ldr r1, ={wd_enable}",
        "    str r1, [r0]",
        "    push {{r4, r5, r6, lr}}",
        // 0. SIO and core 1 reset through the PSM, core 0 held on
        // (embassy-rp's own pre_init, which this replaces).
        "    ldr r0, ={psm_on}",
        "    ldr r1, ={proc0}",
        "    bl kiseki_write_wait",
        "    ldr r0, ={psm_off}",
        "    ldr r1, ={sio_proc1}",
        "    bl kiseki_write_wait",
        "    movs r1, #0",
        "    bl kiseki_write_wait",
        "    ldr r0, ={psm_on}",
        "    movs r1, #0",
        "    bl kiseki_write_wait",
        // 1. IO_BANK0 and PADS_BANK0 out of reset.
        "    ldr r0, ={resets_clr}",
        "    ldr r1, ={bank0}",
        "    str r1, [r0]",
        "    ldr r0, ={resets_done}",
        "    ldr r3, ={spin}",
        "2:  ldr r2, [r0]",
        "    ands r2, r1",
        "    cmp r2, r1",
        "    beq 3f",
        "    subs r3, #1",
        "    bne 2b",
        // 2. Levels, output enables, then FUNCSEL = SIO for the safe pins.
        "3:  ldr r0, ={sio}",
        "    ldr r1, ={high}",
        "    str r1, [r0, #0x14]",
        "    ldr r2, ={low}",
        "    str r2, [r0, #0x18]",
        "    orrs r1, r2",
        "    str r1, [r0, #0x24]",
        "    ldr r0, ={io_ctrl0}",
        "    movs r2, #5",
        "    movs r3, #30",
        "4:  lsrs r1, r1, #1",
        "    bcc 5f",
        "    str r2, [r0]",
        "5:  adds r0, #8",
        "    subs r3, #1",
        "    bne 4b",
        // 3. The image into SRAM, read back.
        "    ldr r0, =__kiseki_ram_start",
        "    ldr r1, =__kiseki_ram_end",
        "    ldr r2, =__kiseki_ram_load",
        "    bl kiseki_copy_checked",
        "    cmp r0, #0",
        "    bne 8f",
        // 4. The vector table into SRAM, read back, VTOR.
        "    ldr r0, =__kiseki_vectors",
        "    ldr r1, =__kiseki_vectors_end",
        "    ldr r2, =__vector_table",
        "    bl kiseki_copy_checked",
        "    cmp r0, #0",
        "    bne 8f",
        "    ldr r0, ={vtor}",
        "    ldr r1, =__kiseki_vectors",
        "    str r1, [r0]",
        "    dsb",
        "    isb",
        "    pop {{r4, r5, r6, pc}}",
        // A copy that does not read back: halt in flash, pins safe.
        "8:  cpsid i",
        "9:  b 9b",
        // r0 = destination, r1 = its end, r2 = source (word aligned):
        // copy, then compare; r0 = 0 when equal, 1 otherwise. Clobbers
        // r2-r6.
        ".thumb_func",
        "kiseki_copy_checked:",
        "    mov r4, r0",
        "    mov r5, r2",
        "6:  cmp r0, r1",
        "    bhs 7f",
        "    ldm r2!, {{r3}}",
        "    stm r0!, {{r3}}",
        "    b 6b",
        "7:  cmp r4, r1",
        "    bhs 22f",
        "    ldm r4!, {{r3}}",
        "    ldm r5!, {{r6}}",
        "    cmp r3, r6",
        "    bne 23f",
        "    b 7b",
        "22: movs r0, #0",
        "    bx lr",
        "23: movs r0, #1",
        "    bx lr",
        // r0 = register, r1 = value: store, then read until it reads back
        // (at most `spin` reads). Clobbers r2, r3.
        ".thumb_func",
        "kiseki_write_wait:",
        "    str r1, [r0]",
        "    ldr r3, ={spin}",
        "24: ldr r2, [r0]",
        "    cmp r2, r1",
        "    beq 25f",
        "    subs r3, #1",
        "    bne 24b",
        "25: bx lr",
        "    .ltorg",
        ".size __wrap___pre_init, . - __wrap___pre_init",
        wd_clr = const super::WATCHDOG_CTRL_CLR,
        wd_enable = const super::WATCHDOG_ENABLE,
        resets_clr = const super::RESETS_RESET_CLR,
        resets_done = const super::RESETS_RESET_DONE,
        bank0 = const super::BANK0_BITS,
        spin = const super::RESET_SPIN,
        sio = const super::SIO_BASE,
        high = const crate::board::SAFE_HIGH,
        low = const crate::board::SAFE_LOW,
        io_ctrl0 = const super::IO_GPIO0_CTRL,
        vtor = const super::SCB_VTOR,
        psm_on = const super::PSM_FRCE_ON,
        psm_off = const super::PSM_FRCE_OFF,
        proc0 = const super::PSM_PROC0,
        sio_proc1 = const super::PSM_SIO_PROC1,
    );
}

// SAFETY: declarations of linker symbols only: their addresses are taken
// (`addr_of!`), never their values read, as `kiseki-fw-stm32/src/ramtext.rs`.
#[allow(unsafe_code)]
unsafe extern "C" {
    static __kiseki_ram_start: u32;
    static __kiseki_ram_end: u32;
}

/// Bytes of code and read-only data the image runs from SRAM.
pub fn bytes() -> usize {
    // Addresses of linker symbols only, never dereferenced.
    (core::ptr::addr_of!(__kiseki_ram_end) as usize)
        .saturating_sub(core::ptr::addr_of!(__kiseki_ram_start) as usize)
}
