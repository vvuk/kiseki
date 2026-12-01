// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! defmt global logger over RTT that never masks interrupts for a frame
//! (ksk-z0tu; replaces defmt-rtt).
//!
//! Shared source: `kiseki-fw-rp` includes this file by `#[path]` (an edit
//! here must build there too: `cargo build-rp && cargo clippy-rp`).
//!
//! defmt-rtt held a critical section (PRIMASK: the G0 has no BASEPRI) for
//! the whole encode and copy of every frame, so a statistics line held
//! SysTick off for up to 0.36 ms. Here only the [`Gate`] operations run in
//! a critical section (a few loads and stores each); encoding and copying
//! into the ring run with interrupts enabled. The rules (frame-atomic
//! staging, busy gate, drop accounting, panic takeover) are in
//! `kiseki_fw_support::log_ring` with host tests; this file is the glue.
//!
//! * The RTT control block is laid out exactly as defmt-rtt's (symbol
//!   `_SEGGER_RTT`, one up-channel named `defmt`, 1024 bytes), so probe-rs
//!   finds and decodes it as before.
//! * A context that finds the logger busy (an interrupt arriving while
//!   thread mode or a lower-priority interrupt is mid-frame) drops its line
//!   and counts it; one that finds the ring too full drops its frame whole
//!   (the write cursor moves once, at the end). It never waits; the
//!   channel's blocking-mode flag (set by probe-rs) is ignored.
//! * A line logged inside a line by the same context (a `Format` impl that
//!   logs) is dropped and counted; the outer line completes intact.
//! * After the next line that is written, a line
//!   "N log lines dropped (T since boot)" follows (`println!`: present at
//!   every `DEFMT_LOG` level) (user decision
//!   2026-11-28); [`dropped_total`] gives T for the statistics line.
//! * The panic and fault handlers call [`enter_panic`] with interrupts
//!   disabled for good: they take the logger whatever its state, on a frame
//!   state of their own, after the last published frame; a frame that was
//!   mid-way is abandoned (never published) and its context never resumes.
//!   Without room the panic frame waits for the host only while the host's
//!   read cursor still moves (it gives up after 3 idle steps) and at most
//!   100 ms in any case ([`panic_wait`]), then discards the oldest unread
//!   frames whole, so a debug probe that attaches later still finds the panic
//!   message (unless the watchdog resets the chip first: a reset clears
//!   the ring).

use crate::chip;
use core::cell::{Cell, UnsafeCell};
use core::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use cortex_m::peripheral::SCB;
use cortex_m::peripheral::scb::VectActive;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use kiseki_fw_support::log_ring::{self, Acquire, Gate, Ring, Slot, Stager};

/// RTT buffer size (defmt-rtt's default; probe-rs reads it from the block).
const BUF_SIZE: usize = 1024;

/// RTT mode: non-blocking, trim. The logger never blocks whatever the host
/// writes here.
const MODE_NON_BLOCKING_TRIM: u32 = 1;

/// RTT up-channel descriptor (SEGGER layout).
#[repr(C)]
struct Channel {
    name: *const u8,
    buffer: *mut u8,
    size: u32,
    /// Written by the target.
    write: AtomicU32,
    /// Written by the host.
    read: AtomicU32,
    flags: AtomicU32,
}

/// RTT control block (SEGGER layout, one up-channel, no down-channel).
#[repr(C)]
struct Header {
    id: [u8; 16],
    max_up_channels: u32,
    max_down_channels: u32,
    up_channel: Channel,
}

// SAFETY: the raw pointers only name `NAME` (immutable) and `BUFFER`
// (atomics); the firmware never dereferences them (it writes the buffer
// through `BUFFER`), they exist for the host. The host writes `read` and
// `flags` concurrently over SWD, which is why they (and `write`) are
// atomics; the remaining fields are immutable.
#[allow(unsafe_code)]
unsafe impl Sync for Header {}

/// The ring. Atomic bytes: stores are plain `strb`, and no `unsafe` is
/// needed to write it from several contexts.
static BUFFER: [AtomicU8; BUF_SIZE] = [const { AtomicU8::new(0) }; BUF_SIZE];

static NAME: [u8; 6] = *b"defmt\0";

/// The control block probe-rs looks for by symbol name.
// SAFETY: `no_mangle` on a static: the only other definition of this
// symbol would come from another RTT crate (defmt-rtt, rtt-target), none
// of which is linked; a duplicate is a link error, not UB.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
static _SEGGER_RTT: Header = Header {
    id: *b"SEGGER RTT\0\0\0\0\0\0",
    max_up_channels: 1,
    max_down_channels: 0,
    up_channel: Channel {
        name: NAME.as_ptr(),
        buffer: BUFFER.as_ptr() as *mut u8,
        size: BUF_SIZE as u32,
        write: AtomicU32::new(0),
        read: AtomicU32::new(0),
        flags: AtomicU32::new(MODE_NON_BLOCKING_TRIM),
    },
};

struct Rtt;

impl Ring for Rtt {
    fn size(&self) -> usize {
        BUF_SIZE
    }
    fn read(&self) -> usize {
        _SEGGER_RTT.up_channel.read.load(Ordering::Relaxed) as usize
    }
    fn set_read(&self, r: usize) {
        // Panic mode only (nothing else runs). The host owns this cursor:
        // a host that is attached but stalled (it read nothing during the
        // wait) may be mid-copy of the region discarded here and so see
        // one old line partly overwritten, or store its stale cursor back
        // over this one (the ring then looks fuller than it is; nothing
        // writes after the panic frame). The panic frame itself starts
        // after a delimiter at the old write cursor and is published with
        // one store, so it arrives whole.
        _SEGGER_RTT
            .up_channel
            .read
            .store(r as u32, Ordering::Relaxed);
    }
    fn get(&self, i: usize) -> u8 {
        BUFFER.get(i).map_or(0, |x| x.load(Ordering::Relaxed))
    }
    fn write(&self) -> usize {
        _SEGGER_RTT.up_channel.write.load(Ordering::Relaxed) as usize
    }
    fn set_write(&self, w: usize) {
        // Release: the frame's bytes are stored before the cursor that
        // publishes them.
        _SEGGER_RTT
            .up_channel
            .write
            .store(w as u32, Ordering::Release);
    }
    fn put(&self, i: usize, b: u8) {
        if let Some(x) = BUFFER.get(i) {
            x.store(b, Ordering::Relaxed);
        }
    }
}

/// Ownership and drop accounting (each access a few instructions in a
/// critical section).
static GATE: Mutex<CriticalSectionRawMutex, Cell<Gate>> = Mutex::new(Cell::new(Gate::new()));

/// Frame state of one slot: encoder and stager.
struct Frame {
    enc: defmt::Encoder,
    st: Stager,
}

struct Frames([UnsafeCell<Frame>; 2]);

// SAFETY: a slot is only accessed through `with_frame` by its owner, as the
// gate decides (`Gate::owned`/`finish`: the owner context with no nested
// line of its own open): the normal slot by the context the gate made owner
// (a preempting context is not the owner and never touches it); the panic
// slot only after `enter_panic`, by the panic or fault handler, with
// interrupts disabled for good.
#[allow(unsafe_code)]
unsafe impl Sync for Frames {}

static FRAMES: Frames = Frames([
    UnsafeCell::new(Frame {
        enc: defmt::Encoder::new(),
        st: Stager::idle(),
    }),
    UnsafeCell::new(Frame {
        enc: defmt::Encoder::new(),
        st: Stager::idle(),
    }),
]);

/// Run `f` on `slot`'s frame state. Callers: the owner of `slot` only.
fn with_frame<R>(slot: Slot, f: impl FnOnce(&mut Frame) -> R) -> R {
    let cell = match slot {
        Slot::Normal => &FRAMES.0[0],
        Slot::Panic => &FRAMES.0[1],
    };
    // SAFETY: the caller owns `slot` (see `Frames`), so no other `&mut` to
    // this cell exists: a context preempted inside `with_frame` on the
    // normal slot is either the owner (then the preempting context is not,
    // and does not call this) or the panic handler took over (then it uses
    // the other slot, and the preempted context never resumes). `f` runs
    // only the encoder and stager, no user code, and does not re-enter.
    #[allow(unsafe_code)]
    let frame = unsafe { &mut *cell.get() };
    f(frame)
}

/// Current execution context: 0 thread mode, else exception number.
fn context() -> u16 {
    match SCB::vect_active() {
        VectActive::ThreadMode => 0,
        VectActive::Exception(e) => (i16::from(e.irqn()) + 16) as u16,
        VectActive::Interrupt { irqn } => u16::from(irqn) + 16,
    }
}

/// The slot the calling context may write now, if it owns the line.
fn owned_slot() -> Option<Slot> {
    let ctx = context();
    GATE.lock(|g| g.get().owned(ctx))
}

/// Loop passes of one panic-mode wait step. `cortex_m::asm::delay(n)` runs
/// `n + 1` passes of `subs`/`bne` (cortex-m 0.7.10, `src/asm.rs`); it
/// guarantees at least `n` cycles, not exactly `n`: a pass takes about 3
/// cycles on most cores (1 on a Cortex-M7 that dual-issues it), more with
/// flash wait states. Sized for [`PASS_CYCLES_WORST`] cycles per pass, so a
/// step is at most 1 ms (about 0.5 ms at the nominal 3 cycles on the G0,
/// about 0.17 ms on the H723 at 1 cycle per pass).
const STEP_PASSES: u32 = chip::SYSCLK_HZ / (1000 * PASS_CYCLES_WORST);

/// Assumed worst cycles per `delay` pass: 2 x the nominal 3 (safety factor
/// 2 for wait states). A guess to be measured (hardware-test-queue).
const PASS_CYCLES_WORST: u32 = 6;

/// Worst-case total panic wait in ms (every step takes the worst-case
/// cycles per pass, the host moving the cursor all the time).
const PANIC_WAIT_WORST_MS: u32 =
    log_ring::PANIC_WAIT_STEPS * (STEP_PASSES + 1) * PASS_CYCLES_WORST / (chip::SYSCLK_HZ / 1000);

// At most 100 ms, and at most a fifth of the IWDG timeout (status.rs), on
// every chip: the reset must not come during the wait.
const _: () = assert!(PANIC_WAIT_WORST_MS <= 100);
const _: () = assert!(PANIC_WAIT_WORST_MS * 5 <= crate::status::WATCHDOG_TIMEOUT_MS);

/// One panic-mode wait step (see [`STEP_PASSES`]).
fn panic_wait() {
    cortex_m::asm::delay(STEP_PASSES);
}

/// Normal lines never wait.
fn no_wait() {}

/// Lines dropped since boot (statistics line).
pub fn dropped_total() -> u32 {
    GATE.lock(|g| g.get().total())
}

/// Panic and fault handlers, interrupts already disabled for good: take
/// the logger. False if already taken (nested panic or a fault in the
/// panic handler): log nothing more.
pub fn enter_panic() -> bool {
    GATE.lock(|g| {
        let mut x = g.get();
        let r = x.enter_panic();
        g.set(x);
        r
    })
}

#[defmt::global_logger]
struct Logger;

// SAFETY: defmt requires `acquire`/`release` to exclude other writers of a
// frame. Here a frame's writer is the gate's owner; contexts that are not
// the owner write nothing (`owned_slot`), so frames never interleave
// (log_ring's interleaving test), and nothing here blocks or re-enters a
// frame in progress (the report line is a new frame after release).
#[allow(unsafe_code)]
unsafe impl defmt::Logger for Logger {
    fn acquire() {
        let ctx = context();
        let got = GATE.lock(|g| {
            let mut x = g.get();
            let r = x.acquire(ctx);
            g.set(x);
            r
        });
        if let Acquire::Owner(slot) = got {
            with_frame(slot, |f| {
                let panic = slot == Slot::Panic;
                f.st = Stager::begin(&Rtt, panic);
                let Frame { enc, st } = f;
                if panic {
                    enc.start_frame(|b| st.stage(&Rtt, b, &mut panic_wait));
                } else {
                    enc.start_frame(|b| st.stage(&Rtt, b, &mut no_wait));
                }
            });
        }
    }

    unsafe fn write(bytes: &[u8]) {
        if let Some(slot) = owned_slot() {
            with_frame(slot, |f| {
                let Frame { enc, st } = f;
                if slot == Slot::Panic {
                    enc.write(bytes, |b| st.stage(&Rtt, b, &mut panic_wait));
                } else {
                    enc.write(bytes, |b| st.stage(&Rtt, b, &mut no_wait));
                }
            });
        }
    }

    unsafe fn flush() {
        // Never wait for the host.
    }

    unsafe fn release() {
        let ctx = context();
        // A dropped line (another context's, or nested in this context's
        // own line) ends here without touching the owner's frame.
        let Some(slot) = GATE.lock(|g| {
            let mut x = g.get();
            let r = x.finish(ctx);
            g.set(x);
            r
        }) else {
            return;
        };
        let written = with_frame(slot, |f| {
            let Frame { enc, st } = f;
            if slot == Slot::Panic {
                enc.end_frame(|b| st.stage(&Rtt, b, &mut panic_wait));
            } else {
                enc.end_frame(|b| st.stage(&Rtt, b, &mut no_wait));
            }
            let s = core::mem::replace(st, Stager::idle());
            s.commit(&Rtt)
        });
        let report = GATE.lock(|g| {
            let mut x = g.get();
            let r = x.release(written);
            g.set(x);
            r
        });
        if let Some(r) = report {
            // `println!` is never compiled out by DEFMT_LOG, so the report
            // (which the gate expects as this context's next line) exists
            // at every log level.
            defmt::println!(
                "{=u32} log lines dropped ({=u32} since boot)",
                r.dropped,
                r.total
            );
        }
    }
}
