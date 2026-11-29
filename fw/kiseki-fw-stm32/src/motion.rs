// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The motion interrupt and the shared device.
//!
//! The `kiseki_fw_core::Device` (the step-2 wrapper around fw-core's motion,
//! housekeeping and link cores) lives in [`DEVICE`], a critical-section mutex
//! (Cortex-M0+ has no CAS atomics; `critical-section-single-core` masks
//! interrupts). Two contexts use it:
//!
//! * the **SysTick exception** at [`MOTION_HZ`] runs `Device::tick`: the
//!   fast path every tick (pin schedule, segment evaluation and step
//!   bursts, trigger and keepalive checks, Triggered/GroupStopped/fault
//!   messages), then one housekeeping item of fw-core's rotation (thermal,
//!   credits, host-loss watchdog, sensors, probe batches, or the board
//!   chore: the supervisor-beat check here), then step-overrun faults and
//!   the tick-overrun check (body longer than the period while moving:
//!   `Late` from `System`, StopMotion) (driver enables follow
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
//! SysTick (core clock / [`SYSTICK_RELOAD`]) is the motion interrupt: a
//! system exception on every Cortex-M, at the highest priority set at boot
//! (`chip/`, ksk-dhie step 1). It is derived from the same SYSCLK as TIM2 (64 MHz on the G0, 400 MHz
//! on the H723), so
//! motion ticks and device ticks do not drift apart. fw-core decides what is
//! due from TIM2 (`Device::tick` reads `now()`), so a late SysTick (the lock
//! held by `handle`) delays work but loses nothing: the next tick catches up.

use crate::board;
use crate::hal::{BoardHal, TICK_HZ};
use crate::outbox::{ChannelOutbox, TxChannel};
use core::cell::{Cell, RefCell};
use core::sync::atomic::{AtomicBool, Ordering};
use cortex_m::peripheral::SYST;
use cortex_m::peripheral::syst::SystClkSource;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use kiseki_fw_core::Device;
use kiseki_fw_support::tick_guard::{TickGuard, Verdict};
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

/// The receiving task's tail copies for segment work done before the
/// device lock (`Device::handle_prepared`, ksk-t9n3).
pub type Prep = kiseki_fw_core::EnqueuePrep<{ board::MOTOR_COUNT }>;

/// The device of this build: the board's motors and pins.
pub type KisekiDevice = Device<BoardHal, { board::MOTOR_COUNT }, QUEUE_DEPTH, PIN_SLOTS>;

/// The device, shared between the motion interrupt and the USB task.
///
/// On 128 KiB boards (`small_flash`, build.rs) a reference to
/// [`DEVICE_STORE`]: `None` is a null pointer, so the static is
/// zero-initialised (.bss). The device is still built on the stack and
/// moved in once at boot. `Option<KisekiDevice>` puts its whole initial
/// image (6 KiB on the EBB36, 16 KiB on the SKR; all but the niche byte
/// zero) into flash as .data. The other boards keep the value in place:
/// the reference costs the motion tick a pointer load, and their tick
/// code stays as it was (ksk-184d).
#[cfg(small_flash)]
pub static DEVICE: Mutex<CriticalSectionRawMutex, RefCell<Option<&'static mut KisekiDevice>>> =
    Mutex::new(RefCell::new(None));
#[cfg(not(small_flash))]
pub static DEVICE: Mutex<CriticalSectionRawMutex, RefCell<Option<KisekiDevice>>> =
    Mutex::new(RefCell::new(None));

/// Storage of the device (uninitialised until [`install`], .bss).
#[cfg(small_flash)]
static DEVICE_STORE: static_cell::StaticCell<KisekiDevice> = static_cell::StaticCell::new();

/// Outgoing datagrams from both contexts.
pub static TX: TxChannel = TxChannel::new();

/// Run `f` on the device with the lock held (thread mode). `None` before
/// [`install`]. The hold is measured and recorded under `Site::Other`;
/// callers that can hold it long use [`with_device_at`].
pub fn with_device<R>(f: impl FnOnce(&mut KisekiDevice) -> R) -> Option<R> {
    with_device_at(crate::sites::Site::Other, f)
}

/// [`with_device`] from thread-mode site `site`: the site is marked for
/// the motion interrupt's lateness attribution while the lock is wanted
/// and held, and the hold (TIM2, read inside the critical section at
/// its start and end) is recorded as the site's longest (`sites.rs`).
///
/// Measured inside the lock: a motion tick that became pending during the
/// hold runs the moment the critical section ends, so a timestamp taken
/// after `lock_device` returned also counted that whole interrupt body.
/// The first hardware run (2026-11-28, before this fix) logged holds of
/// 167 to 217 device ticks at every site, the motion tick's own maximum
/// (197) plus the actual hold.
pub fn with_device_at<R>(
    site: crate::sites::Site,
    f: impl FnOnce(&mut KisekiDevice) -> R,
) -> Option<R> {
    let prev = crate::sites::enter(site);
    let r = lock_device(|d| {
        let t0 = crate::hal::TickTimer::now_raw();
        let r = f(d);
        (r, crate::hal::TickTimer::now_raw().wrapping_sub(t0))
    });
    let (r, held) = match r {
        Some((r, held)) => (Some(r), held),
        None => (None, 0),
    };
    crate::sites::leave(prev, site, held);
    r
}

/// The device lock itself, unmeasured (the motion interrupt).
fn lock_device<R>(f: impl FnOnce(&mut KisekiDevice) -> R) -> Option<R> {
    DEVICE.lock(|cell| {
        // Cannot be borrowed already: the lock is a critical section and
        // nothing re-enters it. try_ keeps this panic-free regardless.
        let mut guard = cell.try_borrow_mut().ok()?;
        #[cfg(small_flash)]
        let r = guard.as_mut().map(|d| f(d));
        #[cfg(not(small_flash))]
        let r = guard.as_mut().map(f);
        r
    })
}

/// Wakes [`link_work`]: housekeeping handed the link something to send.
static LINK_WORK: embassy_sync::signal::Signal<CriticalSectionRawMutex, ()> =
    embassy_sync::signal::Signal::new();

/// Thread mode: serialise what housekeeping handed the link (thermal
/// reports, Credits, sensor batches) into [`TX`], woken by the motion
/// interrupt (`Device::set_link_deferred`). Keeps that serialisation out of
/// the motion interrupt (it cost up to 442 device ticks there with a host
/// connected, hardware queue #155).
pub async fn link_work() {
    loop {
        LINK_WORK.wait().await;
        // One message per lock hold: the motion interrupt waits for at
        // most one serialisation (hardware queue #158: the whole batch
        // held the lock 306-353 device ticks).
        while with_device_at(crate::sites::Site::LinkWork, |d| {
            let mut out = ChannelOutbox::new(&TX);
            d.link_work_step(&mut out)
        }) == Some(true)
        {}
    }
}

/// Store the device and, when `start`, start the motion interrupt.
pub fn install(device: KisekiDevice, mut syst: SYST, start: bool) {
    // Called once at boot; a second call (none exists) keeps the first.
    #[cfg(small_flash)]
    let Some(device) = DEVICE_STORE.try_init(device) else {
        // Unreachable (one call site); not silent if it ever happens, and
        // the motion interrupt is not started a second time.
        defmt::error!("motion::install called twice: ignored");
        return;
    };
    DEVICE.lock(|cell| {
        if let Ok(mut g) = cell.try_borrow_mut() {
            *g = Some(device);
        }
    });
    if !start {
        defmt::error!("motion interrupt not started (boot check)");
        return;
    }
    syst.set_clock_source(SystClkSource::Core);
    syst.set_reload(SYSTICK_RELOAD);
    syst.clear_current();
    syst.enable_interrupt();
    syst.enable_counter();
}

/// Layer 2 of the heater safety, motion side: the supervisor's beat,
/// checked every [`BEAT_CHECK_TICKS`] board chores (50 ms; the board chore
/// runs every 8th motion tick, `kiseki_fw_core::CHORE_ROTATION`).
static SUPERVISOR_WATCH: embassy_sync::blocking_mutex::Mutex<
    CriticalSectionRawMutex,
    RefCell<Option<(kiseki_fw_support::stall::StallWatch, u32)>>,
> = embassy_sync::blocking_mutex::Mutex::new(RefCell::new(None));
const BEAT_CHECK_TICKS: u32 =
    MOTION_HZ / 20 / kiseki_fw_core::chore_spacing(kiseki_fw_core::Chore::Board);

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

/// Overrun guard of the motion interrupt (`kiseki_fw_support::tick_guard`).
/// Only [`tick`] touches it.
static GUARD: Mutex<CriticalSectionRawMutex, Cell<TickGuard>> =
    Mutex::new(Cell::new(TickGuard::new()));

/// The guard tripped: the motion interrupt runs only the liveness counter
/// and the safe levels. Written by [`tick`] only (plain store: no CAS on the
/// M0+); read by the supervisor (LED, log).
pub static TICK_TRIPPED: AtomicBool = AtomicBool::new(false);

/// One motion tick.
///
/// **Overrun guard** (user requirement, DECIDED 2026-11-28): every tick's
/// body, as TIM2 at handler entry (the first statement) and at its end
/// (after the statistics), goes to a `TickGuard`. It trips after
/// `TRIP_TICKS` ticks in a row costing at least 7/8 of the period, or when
/// the bodies of a 64-tick window cost at least 7/8 of its wall time;
/// moving or not. [`trip`] then makes everything safe and latches
/// `TickOverrun`; from then on this body is only the liveness counter and
/// the safe levels, so thread mode (USB, the supervisor) always gets the
/// core. Late entry (thread mode held the lock) is not counted, and TIM2 is
/// frozen in a debug halt. The guard does not depend on fw-core being cheap
/// or correct: the cost is measured here, and the tripped path never
/// enters fw-core. A single tick that never returns is not caught (no
/// second interrupt watches this one): the IWDG, when enabled, resets.
fn tick() {
    // First statement: the start of the interrupt body for the cost, so
    // everything below (liveness note, guard, supervisor check, lock
    // entry) is counted.
    let start = crate::hal::TickTimer::now_raw();
    // Liveness of this interrupt for the watchdog feed and the
    // supervisor's motion-stall check (`status.rs`): keeps counting after
    // a trip, so the device stays up and reachable.
    crate::status::note_motion_tick();
    if TICK_TRIPPED.load(Ordering::Relaxed) {
        // Tripped: the outputs are re-forced safe on every tick by
        // register writes (whatever thread mode does), nothing else.
        crate::hal::force_safe_levels();
        return;
    }
    // The thread-mode site marked at entry: a hint, not proof of the
    // cause (a site that released the lock during the interrupt's entry
    // latency shows as the next site or `unmarked`).
    let site = crate::sites::current();
    lock_device(|d| {
        #[cfg(feature = "tick-profile")]
        {
            let now = d.hal().clock.now();
            d.hal_mut().profile.begin(start, now);
        }
        #[cfg(not(feature = "bench-lean"))]
        d.hal_mut().note_tick_entry(start, MOTION_TICK_TICKS, site);
        #[cfg(feature = "bench-lean")]
        let _ = site;
        let mut out = ChannelOutbox::new(&TX);
        // Fast path every tick, then one housekeeping item
        // (`Device::tick`, ksk-2v2n). The board chore is ours: the
        // supervisor-beat check.
        // `link`: the chore handed the link something (no ring loads on
        // a tick whose chore announced nothing).
        #[cfg(all(feature = "bench-stream", not(feature = "bench-lean")))]
        let starts0 = d.segment_starts();
        let (chore, link) = d.tick_link(&mut out);
        if link {
            LINK_WORK.signal(());
        }
        if chore == kiseki_fw_core::Chore::Board && supervisor_stalled() {
            d.supervisor_lost();
        }
        #[cfg(not(feature = "bench-lean"))]
        let chore_end = d.hal().clock.now();
        #[cfg(not(feature = "bench-lean"))]
        let _fast = d.hal_mut().note_split(start, chore, chore_end);
        #[cfg(all(feature = "bench-stream", not(feature = "bench-lean")))]
        if d.motion_hint() || d.segment_starts() != starts0 {
            crate::hal::note_moving_fast(_fast, d.segment_starts() != starts0);
        }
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
        #[cfg(feature = "slow-tick-test")]
        slow_tick_test(d, start);
        let cost = d.hal().clock.now().wrapping_sub(start);
        d.hal_mut().note_tick_cost(cost);
        // `moving` = the fast-path motion hint (an active motor; ksk-2v2n).
        // Before the split it was `motor_busy` (active or a non-empty
        // queue): a queued stream that has not been made active does not
        // count. Benign: such a motor becomes active only through a later
        // `handle`, after which the hint is set. It can also stay `true`
        // for one tick after the last stream ended.
        let moving = d.motion_hint();
        if d.hal_mut().note_overrun(cost, MOTION_TICK_TICKS, moving) {
            // The interrupt body took longer than its period for
            // `OVERRUN_FAULT_TICKS` ticks in a row while moving: stop
            // motion (`Late`, detail = cost in device ticks of the last
            // one; latched once like every StopMotion fault). The guard
            // below acts later and harder, moving or not.
            let tick = d.hal().clock.now();
            d.raise_fault(Fault {
                source: FaultSource::System,
                code: FaultCode::Late,
                severity: Severity::StopMotion,
                tick,
                detail: cost,
            });
        }
        #[cfg(feature = "tick-profile")]
        {
            let now = d.hal().clock.now();
            d.hal_mut()
                .profile
                .mark(crate::hal::PROFILE_PHASES - 1, now);
        }
    });
    // Outside the lock and fw-core: the end of the whole body.
    let end = crate::hal::TickTimer::now_raw();
    let cost = end.wrapping_sub(start);
    let verdict = GUARD.lock(|g| {
        let mut guard = g.get();
        let v = guard.tick(start, end, MOTION_TICK_TICKS);
        g.set(guard);
        v
    });
    if verdict == Verdict::Trip {
        trip(cost);
    }
}

/// The guard tripped: everything safe first, by register writes that need
/// nothing from fw-core (heaters, fans, driver enables, STEP), then through
/// the device (every exposed pin and the LED inactive, `TickOverrun`
/// latched, which stops motion, releases the drivers and disarms the
/// heaters, and refuses motion, enables and heating until reset), then
/// the tick body stops for good ([`TICK_TRIPPED`]).
fn trip(cost: u32) {
    crate::hal::force_safe_levels();
    TICK_TRIPPED.store(true, Ordering::Relaxed);
    lock_device(|d| {
        d.tick_overrun(cost);
        d.hal_mut().all_off();
    });
    crate::hal::force_safe_levels();
    defmt::error!(
        "motion tick over budget (8 in a row or the 64-tick window above 7/8; last {} device ticks, period {}): TickOverrun, every output safe, motion interrupt stopped until reset",
        cost,
        MOTION_TICK_TICKS
    );
}

#[cortex_m_rt::exception]
fn SysTick() {
    tick();
    #[cfg(feature = "log-flood-test")]
    {
        use core::sync::atomic::AtomicU32;
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.load(Ordering::Relaxed).wrapping_add(1);
        N.store(n, Ordering::Relaxed);
        if n.is_multiple_of(50) {
            defmt::info!("log-flood-test: interrupt line {=u32}", n / 50);
        }
    }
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

/// `slow-tick-test` feature: from 5 s after boot (USB is up by then) every
/// tick body spins until it has lasted two periods, as a too-slow fw-core
/// would. The guard must trip within `TRIP_TICKS` ticks; USB stays up and
/// the device answers identify and `kiseki/bootloader/enter`.
#[cfg(feature = "slow-tick-test")]
fn slow_tick_test(d: &mut KisekiDevice, start: u32) {
    let n = crate::status::MOTION_TICKS.load(Ordering::Relaxed);
    if n < 5 * MOTION_HZ {
        return;
    }
    while d.hal().clock.now().wrapping_sub(start) < 2 * MOTION_TICK_TICKS {}
}
