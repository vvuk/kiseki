// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The second core: it runs the motion tick and nothing else
//! (`docs/rp2040.md`, "Two cores").
//!
//! * [`launch`] (core 0, once, after `motion::install`): paints core 1's
//!   stack, publishes its bounds for the HardFault entry (`panic.rs`), and
//!   starts core 1 through embassy-rp's `spawn_core1` (the boot ROM's
//!   FIFO handshake, RP2040 datasheet 2.8.2). The
//!   vector table is core 0's (VTOR of the SRAM copy), so core 1 runs from
//!   SRAM too.
//! * Core 1's entry ([`core1_main`]): masks the two NVIC lines `spawn_core1`
//!   enabled on core 1 (IO_IRQ_BANK0 by embassy-rp's `gpio::init`,
//!   SIO_IRQ_PROC1 for its flash-write pause), checks that no line is left
//!   enabled, then starts core 1's own SysTick (each Cortex-M0+ has its own SysTick
//!   and NVIC, DS 2.3, printed p. 26) and sleeps
//!   between ticks. SysTick keeps its reset priority 0, the highest; with
//!   no NVIC line enabled nothing else can run on core 1.
//! * The doorbell (`kiseki_fw_support::dual_core::Doorbell`): core 1 pushes
//!   a word into its FIFO to core 0 ([`ring`]); core 0's SIO_IRQ_PROC0
//!   ([`SIO_IRQ_PROC0`]) drains it and signals thread mode's link work.
//!   One store from the tick, no lock.
//!
//! Core 1 takes no critical section once its entry runs: embassy-rp's
//! implementation masks interrupts on the calling core and spins on
//! hardware spinlock 31, which core 0 holds in every critical section it
//! takes, so the tick would wait behind core 0. (embassy-rp's start-up
//! code before the entry takes one, in `gpio::init`, before any tick.)
//! `fw/check-rp-ram.sh` checks that nothing reachable from SysTick or
//! [`core1_main`] masks interrupts, touches spinlock 31, calls the
//! critical-section acquire or the defmt logger, or transfers control
//! indirectly (a jump table inside one function excepted), and bounds
//! core 1's stack use.

use core::sync::atomic::{AtomicU32, Ordering};
use cortex_m::peripheral::{NVIC, SYST};
use embassy_rp::interrupt::InterruptExt;
use embassy_rp::multicore::Stack;
use embassy_rp::pac;
use embassy_rp::pac::interrupt;
use kiseki_fw_support::dual_core::{Doorbell, RingCount};

/// Core 1's stack (bytes). `fw/check-rp-ram.sh` bounds its worst-case use
/// from the linked image (every path from core 1's entry, SysTick and the
/// fault handlers, with the exception frames) and refuses an image whose
/// bound is above half of it; the bench reads the real use by the paint
/// (hwtest). The script holds the same number.
pub const STACK_BYTES: usize = 8192;

/// The bottom bytes embassy-rp's `spawn_core1` protects with core 1's MPU
/// (`install_stack_guard`: one 32-byte subregion, no access; the stack is
/// 32-byte aligned, so it is the stack's first 32 bytes). Only an access
/// that lands in them faults: a frame larger than 32 bytes can step over
/// them (`PAD_BYTES`).
pub const GUARD_BYTES: u32 = 32;

/// Unused bytes right below the stack, inside the same static: the one
/// frame that steps over the guard lands in them, not in another static.
/// Calls made from below the guard go further down unguarded, so the pad
/// does not contain an overflow; the stack bound does. At least the largest frame of core 1's code plus an exception frame
/// (`fw/check-rp-ram.sh` checks that, and the static's size; the script
/// holds the same number). Painted like the stack, so the bench sees any
/// write there.
pub const PAD_BYTES: usize = 1024;

/// Paint written over core 1's stack and the pad before the launch: the
/// bench reads how much of it is left (the stack's high-water mark) over
/// SWD.
pub const PAINT: u8 = 0xC5;

/// Core 1's stack with the pad below it, in this order (`repr(C)`).
#[repr(C)]
struct Core1Stack {
    pad: [u8; PAD_BYTES],
    stack: Stack<STACK_BYTES>,
}

// The stack starts right above the pad (the pad is a whole number of the
// stack's 32-byte alignment, so no padding between them).
const _: () =
    assert!(core::mem::offset_of!(Core1Stack, stack) == PAD_BYTES && PAD_BYTES.is_multiple_of(32));

/// Core 1's stack, in `.bss` (zeroed at boot like every static), handed
/// to `spawn_core1` once.
static STACK: static_cell::ConstStaticCell<Core1Stack> =
    static_cell::ConstStaticCell::new(Core1Stack {
        pad: [0; PAD_BYTES],
        stack: Stack::new(),
    });

/// The lowest stack pointer from which core 1's HardFault entry reads an
/// exception frame (the stack's bottom above the MPU guard), and the
/// stack's top (where the fault handler then runs). Written by core 0
/// before the launch, read by the HardFault entry's assembly (`panic.rs`).
pub static STACK_LO: AtomicU32 = AtomicU32::new(0);
/// See [`STACK_LO`].
pub static STACK_TOP: AtomicU32 = AtomicU32::new(0);

// Core 1's stack top must be 8-byte aligned (AAPCS) and its size leave
// room above the guard.
const _: () = assert!(STACK_BYTES.is_multiple_of(8) && STACK_BYTES > 1024);

/// The calling core (SIO CPUID: 0 or 1; datasheet 2.3.1.7, Table 17,
/// printed p. 40: "Value is 0 when read from processor core 0, and 1 when
/// read from processor core 1"). One single-cycle IOPORT read.
#[inline(always)]
pub fn current() -> u8 {
    pac::SIO.cpuid().read() as u8
}

/// The pinning of the motion state (`motion::MOTION`): installed by core
/// 0 in `main`, used by core 1's SysTick only.
pub struct MotionCore;

// SAFETY: `current` reads SIO CPUID, which the datasheet defines as the id
// of the reading core (0 or 1, distinct; quoted at `current`), the
// contract of `Core`.
#[allow(unsafe_code)]
unsafe impl kiseki_fw_support::irq_cell::Core for MotionCore {
    const OWNER: u8 = 1;
    const INSTALLER: u8 = 0;
    #[inline(always)]
    fn current() -> u8 {
        current()
    }
}

/// The wake-up of thread mode's link work (core 1 rings, core 0 takes).
pub static DOORBELL: Doorbell = Doorbell::new();

/// Core 1: wake thread mode's link work (after publishing what it should
/// take in). At most one word outstanding ([`Doorbell`]); a full FIFO
/// (eight words core 0 has not read, so its interrupt is pending) takes
/// none.
#[inline(always)]
pub fn ring(n: &mut RingCount) {
    DOORBELL.ring(n, || {
        let fifo = pac::SIO.fifo();
        if fifo.st().read().rdy() {
            fifo.wr().write_value(0);
        }
    });
}

/// Core 0's inter-core FIFO interrupt: drain the words core 1 pushed,
/// clear the FIFO's sticky error flags, wake the link work. Enabled on
/// core 0 only ([`launch`]), at the HAL level like every NVIC line.
#[interrupt]
fn SIO_IRQ_PROC0() {
    let fifo = pac::SIO.fifo();
    // At most the FIFO's depth (8 words, DS 2.3.1) plus what core 1
    // pushes meanwhile (one at a time, behind the doorbell flag): bounded.
    let mut n = 0u32;
    while fifo.st().read().vld() && n < 64 {
        let _ = fifo.rd().read();
        n += 1;
    }
    // ROE and WOF are sticky; a write to FIFO_ST clears them (DS 2.3.1.7,
    // Table 17; embassy-rp's `multicore` clears them the same way).
    fifo.st().write_value(pac::sio::regs::FifoSt(0));
    crate::motion::wake_link();
}

/// What core 0 hands to core 1: its SysTick and NVIC (each core's own
/// registers at the same addresses; the handles only grant access, and
/// core 0 never uses them again).
pub struct Core1Parts {
    /// SysTick (core 1's own once core 1 uses it).
    pub syst: SYST,
    /// The NVIC (core 1's own once core 1 uses it).
    pub nvic: NVIC,
}

/// Start core 1 (core 0, once). `false`: the stack was taken already
/// (never: `main` runs once), nothing started.
///
/// embassy-rp 0.10.0's `spawn_core1` resets core 1 (PSM FRCE_OFF), passes
/// it the vector table, the stack pointer and the entry through the FIFO
/// handshake, and waits for core 1 to answer. It does not return if core 1
/// never answers, and panics if it answers wrong 16 times: either way the
/// watchdog, armed before, resets the chip with the pins safe (the panic
/// handler forces them; a hang leaves them at `safe::after_init`'s levels,
/// with no motion interrupt yet).
pub fn launch(
    core1: embassy_rp::Peri<'static, embassy_rp::peripherals::CORE1>,
    parts: Core1Parts,
) -> bool {
    let Some(Core1Stack { pad, stack }) = STACK.try_take() else {
        return false;
    };
    pad.fill(PAINT);
    stack.mem.fill(PAINT);
    let bottom = stack.mem.as_ptr() as u32;
    let top = bottom.wrapping_add(STACK_BYTES as u32);
    STACK_LO.store(bottom.wrapping_add(GUARD_BYTES), Ordering::Release);
    STACK_TOP.store(top, Ordering::Release);
    // Any stale word in core 0's receive FIFO is drained by the launch's
    // handshake (`fifo_drain`) and by the interrupt below.
    embassy_rp::multicore::spawn_core1(core1, stack, move || core1_main(parts));
    // The doorbell's interrupt, on core 0 only.
    embassy_rp::interrupt::SIO_IRQ_PROC0.unpend();
    // SAFETY: unmasking an NVIC line can break a critical section that
    // relies on it staying masked; this firmware has none. Its locks are
    // PRIMASK critical sections with a hardware spinlock, and thread-mode
    // mutexes (`motion::LINK`, a `ThreadModeRawMutex`) that interrupts
    // never take. The handler above is defined and touches only SIO and
    // the link work's signal.
    #[allow(unsafe_code)]
    unsafe {
        embassy_rp::interrupt::SIO_IRQ_PROC0.enable()
    };
    true
}

/// Core 1's entry (from `spawn_core1`, on core 1's stack, interrupts on).
/// Out of line: `fw/check-rp-ram.sh` starts its walk of core 1's code here.
#[inline(never)]
fn core1_main(parts: Core1Parts) -> ! {
    // `spawn_core1` enabled these on this core's NVIC; neither belongs
    // here (core 0 serves the GPIO interrupt; no flash is written once
    // core 1 runs, so nothing sends the pause token).
    embassy_rp::interrupt::IO_IRQ_BANK0.disable();
    embassy_rp::interrupt::SIO_IRQ_PROC1.disable();
    // Nothing else may be enabled on core 1 (NVIC ISER: one word, the
    // RP2040 has 26 lines; DS 2.3.2).
    let enabled = parts.nvic.iser[0].read();
    if enabled == 0 {
        crate::motion::start_tick(parts.syst);
    } else {
        // No tick: core 0's supervisor sees none and latches
        // `MotionStalled`, the watchdog is no longer fed.
        crate::panic::STOP.note(
            1,
            kiseki_fw_support::dual_core::StopKind::Unhandled,
            enabled,
        );
    }
    loop {
        cortex_m::asm::wfi();
    }
}

/// Stop core 1 (core 0's terminal paths): held in reset by the PSM
/// (FRCE_OFF.PROC1, DS 2.13.5, Tables 197-199, printed pp. 166-167), as
/// `spawn_core1` resets it. After the terminal force: core 1 can no
/// longer write anything, and nothing it wrote to SIO overrides the pads.
#[inline(always)]
pub fn stop() {
    pac::PSM.frce_off().modify(|w| w.set_proc1(true));
}
