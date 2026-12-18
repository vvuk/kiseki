// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Panic, HardFault and unhandled exceptions, on either core: interrupts
//! off (on that core), the pins to their safe levels by the terminal force
//! (`safe::force_terminal`: pad overrides that hold whatever SIO or a
//! peripheral drives later, from either core), then the other core: core
//! 0 holds core 1 in reset (`core1::stop`); core 1 leaves a note
//! ([`STOP`]) that ends core 0's watchdog feeding at the supervisor's next
//! period and is logged there. Core 0 then logs the message over defmt
//! (the shared logger is taken over whatever its state, `logger.rs`; core
//! 1 logs nothing: the logger's gate is a critical section). Then stop.
//! Nothing feeds the watchdog any more, so the chip resets about 0.5 s
//! after its last feed, and the watchdog reset puts every pad back in its
//! reset state (`status.rs`, the PSM WDSEL check). No panic is reachable
//! in this crate by design (no alloc, no panics on any input); this is the
//! required handler.

use kiseki_fw_support::dual_core::{StopKind, StopNote};

/// The note of a core that panicked or faulted (`docs/rp2040.md`, "Two
/// cores"); core 0's supervisor reads it.
pub static STOP: StopNote = StopNote::new();

/// After the terminal force: note the stop, and on core 0 hold core 1 in
/// reset. `true` on core 0 (which may then log).
#[inline(always)]
fn stop_other(kind: StopKind, detail: u32) -> bool {
    let core = crate::core1::current();
    let _ = STOP.note(core, kind, detail);
    if core == 0 {
        crate::core1::stop();
        // Again with core 1 held in reset, so nothing it wrote while the
        // first force ran survives. Core 1 writes no IO_BANK0 register
        // after boot: today that is only a precise-pio arm's PIO0 `CTRL`
        // enable, which the pad overrides already mask; this stops those
        // machines again.
        crate::safe::force_terminal();
    }
    core == 0
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    cortex_m::interrupt::disable();
    crate::safe::force_terminal();
    let line = info.location().map_or(0, |l| l.line());
    if stop_other(StopKind::Panic, line) && crate::logger::enter_panic() {
        let (file, line) = info.location().map_or(("?", 0), |l| (l.file(), l.line()));
        defmt::error!(
            "panic at {=str}:{=u32}: {=str}",
            file,
            line,
            info.message()
                .as_str()
                .unwrap_or("(formatted message, not rendered)")
        );
    }
    cortex_m::asm::udf()
}

/// What the HardFault entry found.
enum Fault {
    /// A fault with a usable exception frame: the stacked return address.
    At(u32),
    /// The stack pointer was below the stack: the stack overflowed; its
    /// value. No frame was read.
    StackOverflow(u32),
    /// The stack pointer was above the stack's last frame slot: SP
    /// corrupted, no frame read; its value.
    SpAboveStack(u32),
}

/// Any fault (and the panic's `udf`): pins safe, then halt. Runs on the
/// whole stack of the faulting core (the entry below moved SP to its top).
fn hard_fault(fault: Fault) -> ! {
    cortex_m::interrupt::disable();
    crate::safe::force_terminal();
    let detail = match fault {
        Fault::At(v) | Fault::StackOverflow(v) | Fault::SpAboveStack(v) => v,
    };
    // After a panic the logger is already taken (and the note made):
    // nothing more.
    if stop_other(StopKind::HardFault, detail) && crate::logger::enter_panic() {
        match fault {
            Fault::At(pc) => defmt::error!("hard fault at pc {=u32:#010x}", pc),
            Fault::StackOverflow(sp) => defmt::error!(
                "hard fault: stack overflow (sp {=u32:#010x} below the stack)",
                sp
            ),
            Fault::SpAboveStack(sp) => defmt::error!(
                "hard fault: sp {=u32:#010x} above the stack (no frame read)",
                sp
            ),
        }
    }
    loop {
        cortex_m::asm::nop();
    }
}

// `unsafe` items of this crate, listed in the `unsafe` register in
// docs/decisions.md: the HardFault entry below (assembly), and the default
// handler, which cortex-m-rt requires to be declared `unsafe fn` (it does
// nothing unsafe itself: interrupts off, the terminal force, then spin).

// HardFault entry, the STM32F103's and H7's (`kiseki-fw-stm32/src/panic.rs`,
// `hard_fault_vector`, which carries the exception-entry argument) with
// the RP2040's two stacks, chosen by SIO CPUID (both cores share the
// vector table). Core 1's stack is a static (`core1.rs`) whose bottom 32
// bytes are an MPU no-access region on core 1 (embassy-rp's stack guard):
// an overflow's first access into the guard faults, and so does the
// exception entry's push of the frame there (the derived fault below). Its
// bounds come from `core1::STACK_LO` (the bottom above the guard) and
// `core1::STACK_TOP`, stored by core 0 before the launch; a frame is read
// only if it lies wholly inside them, and the handler then runs at the
// top of core 1's stack. Core 0's stack starts the SRAM at 0x2000_0000 (build.rs
// `ram_image_sections`) and the 16 MiB below it, 0x1F00_0000..0x1FFF_FFFF,
// is no XIP segment the datasheet lists (2.2.2.2, printed p. 24; 2.6.3.1,
// printed p. 124: the eight address MSBs select the segment), and
// "unmapped address ranges raise a bus error when accessed" (2.2, printed
// p. 24): an overflow's first access below the SRAM faults (UNVERIFIED on
// the part; an optional step of the Eddy hwtest checks it), whatever the
// frame size.
// The exception entry then stacks its frame below the SRAM too. The
// RP2040 datasheet defers the M0+'s exception model to the ARMv6-M
// manual (DS 2.4.3.6.1, printed p. 75); there (ARM DDI 0419C, B1.5,
// "Exception entry behavior" and "Derived exceptions on exception
// entry") PushStack decrements SP to the end of the new frame before it
// stores, and "a memory fault on the writes to the stack memory as part
// of the exception entry" is a derived HardFault: set pending and taken
// if the preempted priority is lower than HardFault's, a lockup only if
// it was HardFault's already. So the entry runs with SP lowered and the
// frame unwritten, whatever the preempted code (PRIMASK does not mask
// HardFault). Only the access fact above is UNVERIFIED. If core 0 locks
// up instead, the watchdog resets the chip within 0.5 s, the pins as they
// were until then. If core 1 locks up (its fault handler never runs), it
// stops ticking: that is the hung core 1 of `docs/rp2040.md` ("The
// watchdog"), whose stall layer forces the pins 100 to 150 ms later and
// whose reset follows 500 to 550 ms after the lockup. Any push of the
// handler on that SP would fault at priority -1: lockup. So this entry touches no memory through SP except
// the one frame read, and only from a frame wholly inside the stack
// (core 0: `_stack_end <= SP <= _stack_start - 32`; core 1: `STACK_LO <=
// SP <= STACK_TOP - 32`); in every case it then moves SP to the top of the
// faulting core's stack and branches to the Rust handler, which forces the
// pins first. On core 1 the guard covers 32 bytes: an access into them
// faults, but a frame larger than 32 bytes can step over them, into the
// unused pad below core 1's stack (`core1::PAD_BYTES`). What keeps core 1
// inside its stack is `fw/check-rp-ram.sh`'s bound on its worst-case use
// (half the stack at most). It is in `.HardFault.kiseki`,
// which build.rs places in the SRAM image (`*(.HardFault.*)`), so a fault
// taken while XIP is unavailable (the flash unique-id read in `main`) still
// reaches it. Before `__pre_init` has copied the image (ramimage.rs), the
// vector table in flash points into an SRAM not yet written: only a defect
// in those ~70 instructions of assembly could fault there.
// SAFETY: defines the `HardFault` vector symbol (cortex-m-rt's link.x
// only PROVIDEs a default for it). It reads SIO CPUID, SP, two linker
// symbols (core 0) or two word statics (core 1, written before core 1
// started), loads the stacked PC only from a frame that lies wholly inside
// the calling core's stack region, and only before it writes SP; it writes
// only SP (to the 8-byte aligned top of that core's stack: `_stack_start`
// or `core1::STACK_TOP`), and branches to a Rust function that never
// returns, with r0/r1 as its two `u32` arguments (AAPCS). Nothing returns
// from it.
#[allow(unsafe_code)]
mod hard_fault_vector {
    core::arch::global_asm!(
        ".section .HardFault.kiseki, \"ax\"",
        ".global HardFault",
        ".type HardFault, %function",
        ".thumb_func",
        "HardFault:",
        // r1 = the lowest SP a frame may be read from, r3 = the stack top,
        // of the calling core (SIO CPUID at 0xd000_0000).
        "    ldr r2, ={sio_cpuid}",
        "    ldr r2, [r2]",
        "    cmp r2, #0",
        "    bne 10f",
        "    ldr r1, =_stack_end",
        "    ldr r3, =_stack_start",
        "    b 11f",
        "10:",
        "    ldr r1, ={core1_lo}",
        "    ldr r1, [r1]",
        "    ldr r3, ={core1_top}",
        "    ldr r3, [r3]",
        "11:",
        "    mov r0, sp",
        "    cmp r0, r1",
        "    blo 1f",
        "    mov r2, r3",
        "    subs r2, #32",
        "    cmp r0, r2",
        "    bhi 2f",
        // The frame at SP: its stacked return address at offset 24, read
        // before SP moves.
        "    ldr r0, [r0, #24]",
        "    movs r1, #0",
        "    b 3f",
        // Stack overflow (below) or SP above the stack: no frame; r0 keeps
        // the SP.
        "1:",
        "    movs r1, #1",
        "    b 3f",
        "2:",
        "    movs r1, #2",
        // Every path: the Rust handler on the whole stack of this core.
        "3:",
        "    mov sp, r3",
        "    ldr r2, ={entry}",
        "    bx r2",
        "    .ltorg",
        ".size HardFault, . - HardFault",
        entry = sym super::hard_fault_entry,
        sio_cpuid = const 0xd000_0000u32,
        core1_lo = sym crate::core1::STACK_LO,
        core1_top = sym crate::core1::STACK_TOP,
    );
}

/// Rust side of the `HardFault` entry: `value` is the stacked PC when
/// `kind` is 0, else the SP: below the stack (1) or above it (2).
extern "C" fn hard_fault_entry(value: u32, kind: u32) -> ! {
    hard_fault(match kind {
        0 => Fault::At(value),
        1 => Fault::StackOverflow(value),
        _ => Fault::SpAboveStack(value),
    })
}

/// Any exception or interrupt without a handler: pins safe, the other
/// core stopped or told, then halt.
#[allow(unsafe_code)]
#[cortex_m_rt::exception]
unsafe fn DefaultHandler(irqn: i16) -> ! {
    cortex_m::interrupt::disable();
    crate::safe::force_terminal();
    let _ = stop_other(StopKind::Unhandled, irqn as u32);
    loop {
        cortex_m::asm::nop();
    }
}
