// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Panic, HardFault and unhandled exceptions: interrupts off, the pins to
//! their safe levels by the terminal force (`safe::force_terminal`: pad
//! overrides that hold whatever SIO or a peripheral drives later), the
//! message over defmt (the shared logger is taken over whatever its state,
//! `logger.rs`), then stop. With the watchdog running nothing feeds it any
//! more, so the chip resets about 0.5 s later, and the watchdog reset puts
//! every pad back in its reset state (`status.rs`, the PSM WDSEL check).
//! No panic is reachable in this crate by design (no alloc, no panics on
//! any input); this is the required handler.

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    cortex_m::interrupt::disable();
    crate::safe::force_terminal();
    if crate::logger::enter_panic() {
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
/// whole stack (the entry below moved SP to its top).
fn hard_fault(fault: Fault) -> ! {
    cortex_m::interrupt::disable();
    crate::safe::force_terminal();
    // After a panic the logger is already taken: nothing more.
    if crate::logger::enter_panic() {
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
// the RP2040's stack: the stack starts the SRAM at 0x2000_0000 (build.rs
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
// HardFault). Only the access fact above is UNVERIFIED. If the part
// locks up instead, the watchdog resets it within 0.5 s, the pins as they
// were until then. Any push of the handler on that SP would fault at
// priority -1: lockup. So this entry touches no memory through SP except
// the one frame read, and only from a frame wholly inside the stack
// (`_stack_end <= SP <= _stack_start - 32`); in every case it then moves
// SP to `_stack_start`, the top of the stack, and branches to the Rust
// handler, which forces the pins first. It is in `.HardFault.kiseki`,
// which build.rs places in the SRAM image (`*(.HardFault.*)`), so a fault
// taken while XIP is unavailable (the flash unique-id read in `main`) still
// reaches it. Before `__pre_init` has copied the image (ramimage.rs), the
// vector table in flash points into an SRAM not yet written: only a defect
// in those ~70 instructions of assembly could fault there.
// SAFETY: defines the `HardFault` vector symbol (cortex-m-rt's link.x
// only PROVIDEs a default for it). It reads SP and two linker symbols,
// loads the stacked PC only from a frame that lies wholly inside the stack
// region, and only before it writes SP; it writes only SP (to
// `_stack_start`, the 8-byte aligned top of the stack region), and
// branches to a Rust function that never returns, with r0/r1 as its two
// `u32` arguments (AAPCS). Nothing returns from it.
#[allow(unsafe_code)]
mod hard_fault_vector {
    core::arch::global_asm!(
        ".section .HardFault.kiseki, \"ax\"",
        ".global HardFault",
        ".type HardFault, %function",
        ".thumb_func",
        "HardFault:",
        "    mov r0, sp",
        "    ldr r1, =_stack_end",
        "    cmp r0, r1",
        "    blo 1f",
        "    ldr r1, =(_stack_start - 32)",
        "    cmp r0, r1",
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
        // Every path: the Rust handler on the whole stack.
        "3:",
        "    ldr r2, =_stack_start",
        "    mov sp, r2",
        "    ldr r2, ={entry}",
        "    bx r2",
        "    .ltorg",
        ".size HardFault, . - HardFault",
        entry = sym super::hard_fault_entry,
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

/// Any exception or interrupt without a handler: pins safe, then halt.
#[allow(unsafe_code)]
#[cortex_m_rt::exception]
unsafe fn DefaultHandler(_irqn: i16) -> ! {
    cortex_m::interrupt::disable();
    crate::safe::force_terminal();
    loop {
        cortex_m::asm::nop();
    }
}
