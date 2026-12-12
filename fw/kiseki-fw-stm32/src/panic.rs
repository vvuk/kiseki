// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Panic handler: outputs to their safe state, then stop; the watchdog
//! resets the chip.
//!
//! Replaces `panic-probe`. Interrupts off first (no motion tick can step or
//! re-enable a driver afterwards), then direct GPIO writes force every
//! driver enable and STEP inactive and every heater and PWM output inactive
//! (`hal::force_safe_levels`; it does not take the device lock, which the
//! panic may hold), and light the status LED steadily. Then the message
//! goes out over defmt (the logger is taken over even if some context was
//! mid-line, `logger.rs`) and `udf` raises a HardFault, which probe-rs
//! reports; the HardFault handler below spins with the pins as set.
//!
//! With the independent watchdog running (`status.rs`, default) nothing
//! feeds it any more, so the chip resets about 0.5 s later: every pin is
//! then hi-Z until the next init drives heaters, PWM outputs, enables and STEP
//! inactive again (what the board does in that window: hardware test #20).
//! A HardFault that is not a panic, and any exception or interrupt without
//! a handler, go to the handlers below (same safe levels, then halt). A
//! hang is reset by the IWDG; layer 2 (`status.rs`, `kiseki-fw-support::
//! stall`) forces the safe levels when the motion tick stops. The host
//! learns of it from `kiseki/system/info` (`independent_watchdog`).
//! PROPOSED (docs/decisions.md).

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    cortex_m::interrupt::disable();
    crate::hal::force_safe_terminal();
    crate::hal::force_status_led_on();
    // Take the logger whatever its state (logger.rs): a frame some context
    // was writing is abandoned unpublished; a nested panic logs nothing.
    // Without room in the ring the message waits for the host while it is
    // draining (at most 100 ms, logger.rs; pins are already safe), then
    // replaces the oldest lines. A watchdog reset clears the ring.
    if crate::logger::enter_panic() {
        // File and line always. The message only when it is a plain string
        // (`panic!("lit")`, `assert!(c, "lit")`); `unwrap`, `expect` (its
        // literal too), index and `assert_eq!` carry formatting arguments,
        // which are not rendered: core::fmt would cost about 5 KiB of flash
        // (ksk-184d).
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

// One of this crate's `unsafe` items, listed in the `unsafe` register in
// docs/decisions.md (user decision 2026-11-27): cortex-m-rt requires
// HardFault and the default handler to be declared `unsafe fn`. They do
// nothing unsafe themselves: interrupts off, the same register writes as
// the panic handler (heater, PWM output, driver enable and STEP pins to
// their safe levels), then spin. With the IWDG running it resets the chip
// about 0.5 s later; without it the pins stay safe. Before this a
// non-panic HardFault spun in cortex-m-rt's default handler with every pin
// as it was (a heater phase could stay on).

/// What the HardFault entry found.
enum Fault {
    /// A fault with a usable exception frame: the stacked return address.
    At(u32),
    /// The stack pointer was below the stack (`cfg(stack_below_statics)`):
    /// the stack overflowed; its value. No frame was stacked.
    #[cfg_attr(not(stack_below_statics), allow(dead_code))]
    StackOverflow(u32),
    /// The stack pointer was above the stack's last frame slot
    /// (`cfg(stack_below_statics)`): SP corrupted, no frame read; its value.
    #[cfg_attr(not(stack_below_statics), allow(dead_code))]
    SpAboveStack(u32),
}

/// The HardFault handler's body (any fault that is not a panic, and the
/// panic's own `udf`): outputs safe, then halt.
fn hard_fault(fault: Fault) -> ! {
    cortex_m::interrupt::disable();
    crate::hal::force_safe_terminal();
    crate::hal::force_status_led_on();
    // After a panic (its `udf`) the logger is already taken: nothing more.
    // Where the stack is at the top of RAM (G0) a stack overflow writes
    // over `.bss` and `.data` before anything faults, and a HardFault taken
    // then may fault again here (lockup on the M0+); the pins are already
    // safe, only the message is lost (K-97). The F103 links the stack below
    // the statics (K-618) and the H7 at the bottom of the DTCM (K-665):
    // `HardFault` below.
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

/// HardFault, stack at the top of RAM (G0): cortex-m-rt's entry, which passes
/// the exception frame.
#[cfg(not(stack_below_statics))]
#[allow(unsafe_code)]
#[cortex_m_rt::exception]
unsafe fn HardFault(frame: &cortex_m_rt::ExceptionFrame) -> ! {
    hard_fault(Fault::At(frame.pc()))
}

// HardFault, stack below the statics (`cfg(stack_below_statics)`: the
// F103, K-618, and the H7, whose stack starts the DTCM, K-665). On the H7
// the space below the DTCM, 0x1FF2_0000..0x1FFF_FFFF, is reserved and an
// access there is a bus error (`kiseki_fw_support::chip::dtcm`, with the
// references): 896 KiB, more than any frame, so no frame check is needed;
// the M7 may take the write's bus error imprecisely (the store buffered),
// but a stack read there is precise, and the entry below handles SP below
// the stack either way. The rest of this comment is the F103's case, and
// the exception-entry rules (ARMv7-M, the M3 and the M7 alike).
// F103: an overflow takes SP below `_stack_end`, the start of the
// SRAM, and the first write there faults, provided it lands in the 2032
// reserved bytes just below the SRAM (0x1FFF_F810..0x1FFF_FFFF; RM0008 Rev
// 21, section 3.3, p. 50, and Table 5, p. 55; DS5319 Rev 20, Figure 11,
// p. 34). Further down are the option bytes and the system memory, where
// what a data write does is not documented: a frame larger than the gap
// could write there first and run on. fw/check-stack-frames.sh keeps every
// frame of these images small enough that the first write below the SRAM
// is in the gap (its header has the arithmetic); hwtest 363 (K-619)
// measures the gap and the system memory on the part. Entering HardFault for that
// fault, the core pushes the exception frame at the bad SP; that stacking
// fault is a derived exception, escalated to HardFault, and the handler is
// entered all the same, with SP_main already lowered by the frame size and
// the frame unwritten (ARM DDI 0403E.b, B1.5.6 "Exception entry behavior",
// PushStack() pseudocode, p. B1-588: SP_main is updated before the stores;
// B1.5.11 "Exceptions on exception entry", "Derived exceptions on
// exception entry", pp. B1-603/604: a BusFault STKERR is escalated to
// HardFault, which is taken; B1.5.15, p. B1-613: stacking ends in
// lockup only when taking an NMI at priority -1). The handler then runs at
// priority -1, where a precise BusFault on its own first push locks the
// core up (B1.5.15, p. B1-613, "BusFault on precise data access",
// CCR.BFHFNMIGN = 0): no Rust code may run on that SP. So this entry, in
// assembly and touching no memory through SP except the one read below,
// compares SP with the stack: below `_stack_end` (an overflow) or above
// `_stack_start - 32` (no 32-byte frame fits above it: SP corrupted, and
// reading `[SP+24]` beyond the RAM would lock up too) it keeps SP as the
// value to report and reads no frame; otherwise it loads the stacked PC
// from the frame at SP into a register. Then, on all three paths, it moves
// SP to `_stack_start` (the top of the stack; whatever was there is not
// needed any more, the handler never returns) and branches to the Rust
// handler. So the Rust handler always runs on the whole stack, never on
// the faulting SP: a fault taken with SP at or just above `_stack_end`
// (an ordinary fault, not an overflow) would otherwise have the handler's
// first push write below the SRAM at priority -1, a lockup before the
// outputs are safe. The frame's PC is already in r0 when SP moves, so
// the handler's own stack use, from `_stack_start` down, may overwrite
// the old frame (it does when the fault came with SP near the top) without
// losing it. (A debugger halted in the handler therefore sees the
// handler's own stack, not the faulting call chain: the stacked PC is in
// the log line.) Thread mode runs on the main
// stack (embassy never switches to the process stack), so the frame is
// always at MSP. On the M7 with the FPU in use the frame is the Extended
// one, the Basic frame followed by the FP state (ARM DDI 0403E.b, B1.5.7,
// pp. B1-593/594, Figure B1-4): the stacked PC is still at offset 24. This entry does not handle *lazy*
// FP stacking (an overflow with FPCA set would leave FPCAR pointing below
// the DTCM, and the handler's first FP instruction would lock the core
// up), so H7 images must contain no FP code: `fw/check-h7-ram.sh` fails
// one that does (K-681 is the real fix). Instructions are ARMv6-M ones (the M0+ could use it
// unchanged); the handler is reached with `bx` (no branch range limit).
// SAFETY: defines the `HardFault` vector symbol (cortex-m-rt's link.x
// only PROVIDEs a default for it). It reads SP and two linker symbols,
// loads the stacked PC only from a frame that lies wholly inside the stack
// region (`_stack_end <= SP <= _stack_start - 32`), and only before it
// writes SP; it writes only SP (to `_stack_start`, a valid 8-byte aligned
// top of the stack region), and branches to a Rust function that never
// returns, with r0/r1 as its two `u32` arguments (AAPCS). Nothing returns
// from it.
#[cfg(stack_below_statics)]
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
            // The frame at SP: its stacked return address at offset 24,
            // read before SP moves.
            "    ldr r0, [r0, #24]",
            "    movs r1, #0",
            "    b 3f",
            // Stack overflow (below) or SP above the stack: no frame; r0
            // keeps the SP.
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

/// Rust side of the F103's and H7's `HardFault` entry: `value` is the stacked PC
/// when `kind` is 0, else the SP: below the stack (1) or above it (2).
#[cfg(stack_below_statics)]
extern "C" fn hard_fault_entry(value: u32, kind: u32) -> ! {
    hard_fault(match kind {
        0 => Fault::At(value),
        1 => Fault::StackOverflow(value),
        _ => Fault::SpAboveStack(value),
    })
}

/// Any exception or interrupt without a handler: outputs safe, then halt.
#[allow(unsafe_code)]
#[cortex_m_rt::exception]
unsafe fn DefaultHandler(_irqn: i16) -> ! {
    cortex_m::interrupt::disable();
    crate::hal::force_safe_terminal();
    crate::hal::force_status_led_on();
    loop {
        cortex_m::asm::nop();
    }
}
