// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The motion interrupt and the shared device.
//!
//! The `kiseki_fw_core::Device` lives in [`DEVICE`], a critical-section mutex
//! (Cortex-M0+ has no CAS atomics; `critical-section-single-core` masks
//! interrupts). Two contexts use it:
//!
//! * the **SysTick exception** at [`MOTION_HZ`] runs `Device::poll`: pin
//!   schedule, segment evaluation and step bursts, the host-loss watchdog
//!   (so drivers are released even if the USB tasks are stuck), sensors,
//!   Credit/Fault messages, then step-overrun faults and the tick-overrun
//!   check (body longer than the period while moving: `Late` from
//!   `System`, StopMotion) (driver enables follow
//!   `kiseki/motor/enable` through `StepOutput::set_enabled`);
//! * the **USB receive task** (thread mode) runs `Device::handle` for every
//!   datagram, also under the lock;
//! * the **driver bus task** (`driver_bus.rs`) takes and finishes driver
//!   register jobs under the lock, and runs the UART I/O between those
//!   two without it.
//!
//! Outgoing datagrams from either context go into [`TX`], a
//! critical-section channel the USB transmit task drains.
//!
//! SysTick (core clock / [`SYSTICK_RELOAD`]) is used because its interrupt is
//! enabled through a safe API (the crate forbids `unsafe`; unmasking an NVIC
//! line is `unsafe`). It is derived from the same SYSCLK as TIM2 (64 MHz on the G0, 400 MHz
//! on the H723), so
//! motion ticks and device ticks do not drift apart. fw-core decides what is
//! due from TIM2 (`Device::poll` reads `now()`), so a late SysTick (the lock
//! held by `handle`) delays work but loses nothing: poll catches up.

use crate::board;
use crate::hal::{BoardHal, TICK_HZ};
use crate::outbox::{ChannelOutbox, TxChannel};
use core::cell::RefCell;
use cortex_m::peripheral::SYST;
use cortex_m::peripheral::syst::SystClkSource;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use kiseki_fw_core::Device;
use kiseki_proto::{Fault, FaultCode, FaultSource, Severity};

/// Core clock (SYSCLK), set by `chip::rcc_config`.
pub const SYSCLK_HZ: u32 = crate::chip::SYSCLK_HZ;

/// Motion tick rate: one evaluator sample per motor per tick. PROVISIONAL.
pub const MOTION_HZ: u32 = 20_000;

/// Device ticks per motion tick, reported as `motion_tick_ticks` (400).
pub const MOTION_TICK_TICKS: u32 = TICK_HZ / MOTION_HZ;

/// SysTick reload for [`MOTION_HZ`] (period = reload + 1 core cycles).
pub const SYSTICK_RELOAD: u32 = SYSCLK_HZ / MOTION_HZ - 1;

const _: () = {
    assert!(TICK_HZ.is_multiple_of(MOTION_HZ) && SYSCLK_HZ.is_multiple_of(MOTION_HZ));
    assert!(SYSTICK_RELOAD < (1 << 24), "SysTick is 24-bit");
};

/// Segment queue depth per motor. PROPOSED 64 (48 B per slot: 12 KiB for
/// four motors; the G0B1 has 144 KiB).
pub const QUEUE_DEPTH: usize = 64;

/// Scheduled pin toggles held at once (same as the simulator).
pub const PIN_SLOTS: usize = 8;

/// The device of this build: the board's motors and pins.
pub type KisekiDevice = Device<BoardHal, { board::MOTOR_COUNT }, QUEUE_DEPTH, PIN_SLOTS>;

/// The device, shared between the motion interrupt and the USB task.
pub static DEVICE: Mutex<CriticalSectionRawMutex, RefCell<Option<KisekiDevice>>> =
    Mutex::new(RefCell::new(None));

/// Outgoing datagrams from both contexts.
pub static TX: TxChannel = TxChannel::new();

/// Run `f` on the device with the lock held. `None` before [`install`].
pub fn with_device<R>(f: impl FnOnce(&mut KisekiDevice) -> R) -> Option<R> {
    DEVICE.lock(|cell| {
        // Cannot be borrowed already: the lock is a critical section and
        // nothing re-enters it. try_ keeps this panic-free regardless.
        let mut guard = cell.try_borrow_mut().ok()?;
        guard.as_mut().map(f)
    })
}

/// Store the device and start the motion interrupt.
pub fn install(device: KisekiDevice, mut syst: SYST) {
    DEVICE.lock(|cell| {
        if let Ok(mut g) = cell.try_borrow_mut() {
            *g = Some(device);
        }
    });
    syst.set_clock_source(SystClkSource::Core);
    syst.set_reload(SYSTICK_RELOAD);
    syst.clear_current();
    syst.enable_interrupt();
    syst.enable_counter();
}

/// One motion tick.
/// Layer 2 of the heater safety, motion side: the supervisor's beat,
/// checked every [`BEAT_CHECK_TICKS`] motion ticks (50 ms).
static SUPERVISOR_WATCH: embassy_sync::blocking_mutex::Mutex<
    CriticalSectionRawMutex,
    RefCell<Option<(kiseki_fw_support::stall::StallWatch, u32)>>,
> = embassy_sync::blocking_mutex::Mutex::new(RefCell::new(None));
const BEAT_CHECK_TICKS: u32 = MOTION_HZ / 20;

/// The supervisor task stalled (executor stuck): `true` once its beat has
/// not advanced for `SUPERVISOR_STALL_MS`.
fn supervisor_stalled() -> bool {
    use core::sync::atomic::Ordering;
    SUPERVISOR_WATCH.lock(|c| {
        let Ok(mut g) = c.try_borrow_mut() else {
            return false;
        };
        let beat = crate::status::SUPERVISOR_BEAT.load(Ordering::Relaxed);
        let (w, n) = g.get_or_insert((
            kiseki_fw_support::stall::StallWatch::new(
                beat,
                kiseki_fw_support::stall::SUPERVISOR_STALL_MS,
            ),
            0,
        ));
        *n = n.wrapping_add(1);
        if *n < BEAT_CHECK_TICKS {
            return false;
        }
        *n = 0;
        w.check(beat, 1000 / 20)
    })
}

fn tick() {
    // First statement: the start of the interrupt body for the overrun
    // check, so everything below (liveness note, supervisor check, lock
    // entry) is counted in the cost.
    let start = crate::hal::TickTimer::now_raw();
    // Liveness of this interrupt for the watchdog feed (`status.rs`).
    crate::status::note_motion_tick();
    let stalled = supervisor_stalled();
    with_device(|d| {
        d.hal_mut().note_tick_entry(start, MOTION_TICK_TICKS);
        if stalled {
            d.supervisor_lost();
        }
        let mut out = ChannelOutbox::new(&TX);
        d.poll(&mut out);
        if let Some((motor, steps)) = d.hal_mut().take_overrun() {
            // All steps were emitted (position is right) but the tick ran
            // long: stop everything. `Late` = "a scheduled action was
            // executed late"; detail = the step count of that sample.
            let tick = d.hal().clock.now();
            d.raise_fault(Fault {
                source: FaultSource::Motor(motor),
                code: FaultCode::Late,
                severity: Severity::StopMotion,
                tick,
                detail: kiseki_fw_support::step::overrun_detail(steps),
            });
        }
        #[cfg(feature = "panic-test")]
        panic_test(d);
        let cost = d.hal().clock.now().wrapping_sub(start);
        d.hal_mut().note_tick_cost(cost);
        let moving = (0..board::MOTOR_COUNT).any(|i| d.motor_busy(i as u8));
        if d.hal_mut().note_overrun(cost, MOTION_TICK_TICKS, moving) {
            // The interrupt body took longer than its period for
            // `OVERRUN_FAULT_TICKS` ticks in a row while moving: SysTick
            // keeps pending, the ticks run late and thread mode (USB,
            // supervisor) is starved. Positions are still right (fw-core
            // catches up), but stop: `Late`, detail = cost in device
            // ticks of the last one. Latched once like every StopMotion
            // fault. A single long tick does not fault (it is counted).
            let tick = d.hal().clock.now();
            d.raise_fault(Fault {
                source: FaultSource::System,
                code: FaultCode::Late,
                severity: Severity::StopMotion,
                tick,
                detail: cost,
            });
        }
    });
}

#[cortex_m_rt::exception]
fn SysTick() {
    tick();
}

/// `panic-test` feature: panic 2000 motion ticks (0.1 s) after any motor
/// became busy, so the panic hits with a driver enabled and STEP active.
#[cfg(feature = "panic-test")]
fn panic_test(d: &mut KisekiDevice) {
    use core::sync::atomic::{AtomicU32, Ordering};
    static BUSY_TICKS: AtomicU32 = AtomicU32::new(0);
    let busy = (0..board::MOTOR_COUNT).any(|i| d.motor_busy(i as u8));
    // Only this interrupt touches it: plain load/store (no CAS on M0+).
    let n = if busy {
        BUSY_TICKS.load(Ordering::Relaxed).saturating_add(1)
    } else {
        0
    };
    BUSY_TICKS.store(n, Ordering::Relaxed);
    if n >= 2000 {
        panic!("panic-test: deliberate panic with a motor busy");
    }
}
