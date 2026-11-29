// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! defmt global logger over RTT that never masks interrupts for a frame
//! (ksk-z0tu; replaces defmt-rtt).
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
//! * After the next line that is written, a line
//!   "N log lines dropped (T since boot)" follows (user decision
//!   2026-11-28); [`dropped_total`] gives T for the statistics line.
//! * The panic and fault handlers call [`enter_panic`] with interrupts
//!   disabled for good: they take the logger whatever its state, on a frame
//!   state of their own, after the last published frame; a frame that was
//!   mid-way is abandoned (never published) and its context never resumes.

use core::cell::{Cell, UnsafeCell};
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, Ordering};
use cortex_m::peripheral::SCB;
use cortex_m::peripheral::scb::VectActive;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use kiseki_fw_support::log_ring::{Acquire, Gate, Ring, Slot, Stager};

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
// through `BUFFER`), they exist for the host. Every other field is atomic
// or immutable.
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

/// Owner context + 1 (0: none), for `write`/`release` from a context whose
/// `acquire` dropped the line (defmt calls all three regardless).
static OWNER: AtomicU16 = AtomicU16::new(0);
/// Set once by [`enter_panic`]; from then on only the panic slot is used.
static PANIC: AtomicBool = AtomicBool::new(false);

/// Frame state of one slot: encoder and stager.
struct Frame {
    enc: defmt::Encoder,
    st: Stager,
}

struct Frames([UnsafeCell<Frame>; 2]);

// SAFETY: a slot is only accessed through `with_frame` by its owner: the
// normal slot by the context the gate made owner (no other context gets
// ownership until it releases, and a preempting context that is not the
// owner never touches it); the panic slot only after `enter_panic`, by the
// panic or fault handler, with interrupts disabled for good.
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

/// The slot the calling context owns, if any.
fn owned_slot() -> Option<Slot> {
    if PANIC.load(Ordering::Relaxed) {
        return Some(Slot::Panic);
    }
    if OWNER.load(Ordering::Relaxed) == context() + 1 {
        Some(Slot::Normal)
    } else {
        None
    }
}

/// Lines dropped since boot (statistics line).
pub fn dropped_total() -> u32 {
    GATE.lock(|g| g.get().total())
}

/// Panic and fault handlers, interrupts already disabled for good: take
/// the logger. False if already taken (nested panic or a fault in the
/// panic handler): log nothing more.
pub fn enter_panic() -> bool {
    let first = GATE.lock(|g| {
        let mut x = g.get();
        let r = x.enter_panic();
        g.set(x);
        r
    });
    if first {
        PANIC.store(true, Ordering::Relaxed);
    }
    first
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
            if let Acquire::Owner(Slot::Normal) = r {
                OWNER.store(ctx + 1, Ordering::Relaxed);
            }
            g.set(x);
            r
        });
        if let Acquire::Owner(slot) = got {
            with_frame(slot, |f| {
                f.st = Stager::begin(&Rtt);
                let Frame { enc, st } = f;
                enc.start_frame(|b| st.stage(&Rtt, b));
            });
        }
    }

    unsafe fn write(bytes: &[u8]) {
        if let Some(slot) = owned_slot() {
            with_frame(slot, |f| {
                let Frame { enc, st } = f;
                enc.write(bytes, |b| st.stage(&Rtt, b));
            });
        }
    }

    unsafe fn flush() {
        // Never wait for the host.
    }

    unsafe fn release() {
        let Some(slot) = owned_slot() else {
            return;
        };
        let written = with_frame(slot, |f| {
            let Frame { enc, st } = f;
            enc.end_frame(|b| st.stage(&Rtt, b));
            let s = core::mem::replace(st, Stager::idle());
            s.commit(&Rtt)
        });
        if slot == Slot::Panic {
            return;
        }
        let report = GATE.lock(|g| {
            let mut x = g.get();
            let r = x.release(written);
            OWNER.store(0, Ordering::Relaxed);
            g.set(x);
            r
        });
        if let Some(r) = report {
            defmt::warn!(
                "{=u32} log lines dropped ({=u32} since boot)",
                r.dropped,
                r.total
            );
        }
    }
}
