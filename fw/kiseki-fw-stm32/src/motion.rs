// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The motion interrupt and the two execution contexts (ksk-dhie step 3,
//! `docs/proposals/firmware-contexts-proposal.md`).
//!
//! fw-core's [`Shared`] state is split once at boot ([`install`]) into:
//!
//! * [`Motion`] (`MotionCtx`: M, then H's intake and one chore), owned by
//!   the **SysTick exception** at [`MOTION_HZ`] alone ([`MOTION`], an
//!   `IrqCell`: no lock, nothing thread mode does holds it off except an
//!   interrupt-masked section): the fast path every tick (pin schedule,
//!   segment evaluation and step bursts, trigger and keepalive checks),
//!   then one housekeeping item of fw-core's rotation (thermal, credits,
//!   host-loss watchdog, sensors, or the board chore: the supervisor-beat
//!   check here), then step-overrun faults, the tick-overrun check and the
//!   overrun guard. What M and H send goes into fw-core's transmit ring;
//!   the board's motion half is [`BoardHal`];
//! * [`Link`] (`LinkCtx`: L) in **thread mode**, in [`LINK`] behind a
//!   thread-mode mutex that masks nothing: the USB/CAN receive task
//!   (`handle` for every datagram, once [`link_ready`]), the driver and
//!   socket bus tasks, the eddy probe task, the supervisor and [`link_work`]
//!   (L's transmit path: the ring, fault records, H's messages into
//!   [`TX`]); the board's link half is [`BoardLink`].
//!
//! [`TX`] is filled in thread mode only and drained by the link's transmit
//! task.
//!
//! SysTick (core clock / [`SYSTICK_RELOAD`]) is the motion interrupt: a
//! system exception on every Cortex-M, at the highest priority set at boot
//! (`chip/`, ksk-dhie step 1), except with a timed step output
//! (precise-interrupt, precise-ring), where the step event interrupt
//! (TIM2) is one level above it. It is derived from the same SYSCLK as
//! TIM2 (64 MHz on the G0, 400 MHz on the H723 and H750), so motion ticks
//! and device ticks do not drift apart. fw-core decides what is due from
//! TIM2, so a late SysTick delays work but loses nothing: the next tick
//! catches up.

use crate::board;
use crate::hal::{BoardHal, BoardLink, TICK_HZ};
use crate::outbox::{ChannelOutbox, TxChannel};
use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, Ordering};
use cortex_m::peripheral::SYST;
use cortex_m::peripheral::syst::SystClkSource;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, ThreadModeRawMutex};
use kiseki_fw_core::{LinkCtx, MotionCtx, MotionStore, Shared};
use kiseki_fw_support::irq_cell::{Entry, IrqCell, TickHold};
use kiseki_fw_support::tick_guard::{TickGuard, Verdict};
use kiseki_proto::{Fault, FaultCode, FaultSource, Severity};

/// Core clock (SYSCLK), set by `chip::rcc_config`.
pub const SYSCLK_HZ: u32 = crate::chip::SYSCLK_HZ;

/// Motion tick rate: one evaluator sample per motor per tick, per chip
/// family and step output. G0 burst: 10 kHz
/// (`kiseki_fw_support::step::G0_BURST_PERIOD`, 800 device ticks; user
/// decision 2026-11-30, replacing 20 kHz so that four motors fit, hardware
/// test #73). G0 timed (`step-output "precise-interrupt"` or `"precise-ring"`): 5 kHz
/// (`step_interval::G0_TIMED_PERIOD`; user decision 2026-11-30). F103 and F4 burst:
/// 10 kHz, the G0's (unmeasured on both; their hardware tests). H7
/// burst and precise-dma: 20 kHz. H7 precise-ring: 10 kHz
/// (`step_event_ring::H7_RING_PERIOD`; user decision 2026-12-14,
/// `docs/proposals/h7-precise-ring-proposal.md` decision 2). The
/// housekeeping rotation's rates follow the motion tick (so an H7
/// precise-ring image runs every chore at half the burst image's rate).
#[cfg(all(
    any(chip_family = "g0", chip_family = "f1", chip_family = "f4"),
    not(step_event_irq)
))]
pub const MOTION_HZ: u32 = TICK_HZ / kiseki_fw_support::step::G0_BURST_PERIOD;
/// Motion tick rate (H723 burst: 20 kHz).
#[cfg(all(
    not(any(chip_family = "g0", chip_family = "f1", chip_family = "f4")),
    not(step_event_irq)
))]
pub const MOTION_HZ: u32 = TICK_HZ / kiseki_fw_support::step::H7_BURST_PERIOD;
/// Motion tick rate (G0 timed step output: 5 kHz).
#[cfg(all(step_event_irq, not(chip_family = "h7")))]
pub const MOTION_HZ: u32 = TICK_HZ / kiseki_fw_support::step_interval::G0_TIMED_PERIOD;
/// Motion tick rate (H7 precise-ring: 10 kHz).
#[cfg(all(step_event_irq, chip_family = "h7"))]
pub const MOTION_HZ: u32 = TICK_HZ / kiseki_fw_support::step_event_ring::H7_RING_PERIOD;

/// Device ticks per motion tick, reported as `motion_tick_ticks` (G0 burst
/// 800, G0 timed 1600, H7 burst and precise-dma 400, H7 precise-ring 800).
pub const MOTION_TICK_TICKS: u32 = TICK_HZ / MOTION_HZ;

#[cfg(all(
    any(chip_family = "g0", chip_family = "f1", chip_family = "f4"),
    not(step_event_irq)
))]
const _: () = assert!(MOTION_TICK_TICKS == kiseki_fw_support::step::G0_BURST_PERIOD);
#[cfg(all(
    not(any(chip_family = "g0", chip_family = "f1", chip_family = "f4")),
    not(step_event_irq)
))]
const _: () = assert!(MOTION_TICK_TICKS == kiseki_fw_support::step::H7_BURST_PERIOD);
#[cfg(all(step_event_irq, not(chip_family = "h7")))]
const _: () = assert!(MOTION_TICK_TICKS == kiseki_fw_support::step_interval::G0_TIMED_PERIOD);
#[cfg(all(step_event_irq, chip_family = "h7"))]
const _: () = assert!(MOTION_TICK_TICKS == kiseki_fw_support::step_event_ring::H7_RING_PERIOD);

/// SysTick reload for [`MOTION_HZ`] (period = reload + 1 core cycles) at
/// [`SYSCLK_HZ`]; the reload the image uses is [`systick_reload`].
pub const SYSTICK_RELOAD: u32 = SYSCLK_HZ / MOTION_HZ - 1;

/// The core clock now: [`SYSCLK_HZ`], except on an F1 that runs its
/// crystal-free fallback tree (`chip::sysclk_hz`, 64 MHz).
#[inline(always)]
pub fn sysclk_hz() -> u32 {
    #[cfg(chip_family = "f1")]
    {
        crate::chip::sysclk_hz()
    }
    #[cfg(not(chip_family = "f1"))]
    {
        SYSCLK_HZ
    }
}

/// SysTick reload for [`MOTION_HZ`] at the core clock the image runs at
/// ([`SYSTICK_RELOAD`] except on the F1's fallback tree).
#[inline(always)]
pub fn systick_reload() -> u32 {
    sysclk_hz() / MOTION_HZ - 1
}

const _: () = {
    assert!(TICK_HZ.is_multiple_of(MOTION_HZ) && SYSCLK_HZ.is_multiple_of(MOTION_HZ));
    assert!(SYSTICK_RELOAD < (1 << 24), "SysTick is 24-bit");
};

/// Segment queue depth per motor: the most a device may advertise
/// (`kiseki_proto::MAX_QUEUE_DEPTH`, 127), the depth at which the host's
/// planner spends its whole queue-time budget, except on the F103 (20 KiB
/// of RAM), which keeps 64. 48 B per slot: 24 KiB for four motors, 48 KiB
/// for eight (fw/README.md "Segment queue depth").
pub const QUEUE_DEPTH: usize = if cfg!(chip_family = "f1") {
    64
} else {
    kiseki_proto::MAX_QUEUE_DEPTH as usize
};

/// Scheduled pin toggles held at once (same as the simulator). Zero when
/// the board exposes no host pins (`spare-pins`; `board::PIN_COUNT`
/// is 0): fw-core then compiles the `kiseki/pin/toggle` handler out.
pub const PIN_SLOTS: usize = if board::PIN_COUNT == 0 { 0 } else { 8 };

/// The receiving task's tail copies for segment work done before the
/// link lock (`LinkCtx::handle_prepared`, ksk-t9n3).
pub type Prep = kiseki_fw_core::EnqueuePrep<{ board::MOTOR_COUNT }>;

/// fw-core's shared state of this build (split once at boot).
pub type KisekiShared = Shared<{ board::MOTOR_COUNT }, QUEUE_DEPTH>;
/// M's core of this build, in its static ([`M_CORE`]).
type MStore = MotionStore<{ board::MOTOR_COUNT }, QUEUE_DEPTH, PIN_SLOTS>;
/// The motion interrupt's context (M, H).
pub type Motion = MotionCtx<'static, { board::MOTOR_COUNT }, QUEUE_DEPTH, PIN_SLOTS>;
/// Thread mode's context (L).
pub type Link = LinkCtx<'static, { board::MOTOR_COUNT }, QUEUE_DEPTH, PIN_SLOTS>;
/// [`Link`]'s share of the split, before the context is built.
type LinkParts = kiseki_fw_core::ctx::LinkParts<'static, { board::MOTOR_COUNT }, QUEUE_DEPTH>;

/// fw-core's shared state, split once by [`install`]: built at compile
/// time (every byte zero, so in `.bss`), never on the stack.
///
/// [`SHARED`], [`M_CORE`], [`MOTION`] and [`MOTION_CTX`] are the motion
/// tick's state:
/// on the STM32H7 `memory.x` places them in the DTCM by name (K-665,
/// `build.rs`; single-cycle, where the AXI SRAM is uncached), which no DMA
/// stream and no USB core can reach. So no buffer a DMA stream or the USB
/// core reads or writes may ever be a part of them (of `BoardHal`, say):
/// such a buffer is a static of its own (`precise_dma::RINGS`,
/// `socket_bus::TX_BUF`). Keep the names: `memory.x` matches them, and the
/// link fails if one is missing. [`LINK_STORE`] (thread mode only) stays in
/// the AXI SRAM.
static SHARED: static_cell::ConstStaticCell<KisekiShared> =
    static_cell::ConstStaticCell::new(Shared::new());
/// M's core (about 130 bytes a motor), stored by [`install`] in a frame of
/// its own (`MotionStore::init`), apart from the motion context.
static M_CORE: static_cell::StaticCell<MStore> = static_cell::StaticCell::new();

/// What the motion interrupt owns: M and H, the board's motion half, the
/// overrun guard and the supervisor-beat watch.
pub struct MotionSide {
    /// fw-core's motion context, in [`MOTION_CTX`]: a reference, so that
    /// boot builds it on its own, never together with the rest of this
    /// side (K-615: one frame holding both exceeded the F103's frame
    /// budget, `fw/check-stack-frames.sh`).
    ctx: &'static mut Motion,
    hal: BoardHal,
    /// Overrun guard (`kiseki_fw_support::tick_guard`).
    guard: TickGuard,
    /// Layer 2 of the heater safety, motion side: the supervisor's beat
    /// and the board chores since its last check.
    watch: Option<(kiseki_fw_support::stall::StallWatch, u32)>,
    /// Last statistics request served (`hal::STATS`).
    stats_seen: u32,
    /// `bench-stream`: fast path of moving ticks by kind.
    #[cfg(feature = "bench-stream")]
    split: SplitStats,
}

/// The motion interrupt's state, owned by it (`kiseki_fw_support::irq_cell`:
/// installed once at boot before SysTick starts; thread mode touches it
/// only with interrupts masked or while the interrupt was never started).
static MOTION: IrqCell<MotionSide> = IrqCell::new();
/// fw-core's motion context ([`MotionSide::ctx`]), stored once by
/// [`install`].
static MOTION_CTX: static_cell::StaticCell<Motion> = static_cell::StaticCell::new();

/// The motion interrupt was not started (boot check): thread mode runs
/// M's and H's intake itself so forwarded requests are still answered.
static MOTION_OFF: AtomicBool = AtomicBool::new(false);

/// What thread mode owns: L and the board's link half.
pub struct LinkSide {
    /// fw-core's link context.
    pub ctx: Link,
    /// The board's link half.
    pub hal: BoardLink,
}

/// Thread mode's lock on [`LinkSide`]: a thread-mode mutex, which masks
/// nothing (the motion interrupt never takes it). Tasks are cooperative,
/// so a closure without an await is never interleaved with another task.
/// A reference into [`LINK_STORE`]: `None` is a null pointer, so the
/// static is zero-initialised (.bss).
static LINK: Mutex<ThreadModeRawMutex, RefCell<Option<&'static mut LinkSide>>> =
    Mutex::new(RefCell::new(None));
static LINK_STORE: static_cell::StaticCell<LinkSide> = static_cell::StaticCell::new();

/// Outgoing datagrams (thread mode only: L's replies and its pump of the
/// interrupt's transmit ring).
pub static TX: TxChannel = TxChannel::new();

/// Run `f` on the link side (thread mode). `None` before [`install`].
#[cfg_attr(not(link_can), allow(dead_code))]
pub fn with_link<R>(f: impl FnOnce(&mut LinkSide) -> R) -> Option<R> {
    with_link_at(crate::sites::Site::Other, f)
}

/// [`with_link`] from thread-mode site `site`: the site is marked for the
/// motion interrupt's lateness attribution while it runs, and the time
/// inside (TIM2) is recorded as the site's longest (`sites.rs`). The lock
/// no longer holds the motion interrupt off; the per-site maxima now say
/// how long thread mode's link work takes per site.
pub fn with_link_at<R>(site: crate::sites::Site, f: impl FnOnce(&mut LinkSide) -> R) -> Option<R> {
    let prev = crate::sites::enter(site);
    let r = LINK.lock(|cell| {
        // Cannot be borrowed already: thread mode only, no await inside,
        // and no caller nests it. try_ keeps this panic-free regardless.
        let mut guard = cell.try_borrow_mut().ok()?;
        let l = guard.as_mut()?;
        let t0 = crate::hal::TickTimer::now_raw();
        let r = f(l);
        Some((r, crate::hal::TickTimer::now_raw().wrapping_sub(t0)))
    });
    let (r, held) = match r {
        Some((r, held)) => (Some(r), held),
        None => (None, 0),
    };
    crate::sites::leave(prev, site, held);
    r
}

/// The motion interrupt was not started: M's and H's intake from thread
/// mode (bounded; answers what L forwarded).
fn intake_if_off() {
    if MOTION_OFF.load(Ordering::Relaxed) {
        let _ = MOTION.with(|m| m.ctx.intake_only(&mut m.hal));
    }
}

/// Thread mode: pump the motion interrupt's datagrams into [`TX`]; `true`
/// when the next request may be handled (`LinkCtx::ready`: every command
/// L forwarded taken in and answered, the ring empty). A receive loop
/// handles a request only after this (and a free [`TX`] slot); the wait
/// is at most one motion tick while [`TX`] has room.
#[inline(never)]
pub fn link_ready(site: crate::sites::Site) -> bool {
    intake_if_off();
    with_link_at(site, |l| {
        l.ctx.pump(&mut ChannelOutbox::new(&TX));
        l.ctx.ready()
    })
    .unwrap_or(true)
}

/// The host session ended (`f`: cancel jobs, `host_link_lost`): run `f`,
/// then let M and H take in what L forwarded and drop every datagram
/// they answer with, until they ran twice more (the halt `f` requested
/// raised its records), then clear [`TX`] and start a new session
/// (`outbox::end_session`): nothing of the old session reaches the new
/// one. A busy wait of two motion ticks (bounded at 2 ms by TIM2: the
/// interrupt tripped or locked out still runs its intake). Not used on the
/// UART link, which has no session end (`uart_link.rs`).
#[cfg_attr(link_uart, allow(dead_code))]
pub fn end_session(site: crate::sites::Site, f: impl FnOnce(&mut LinkSide)) {
    let _ = with_link_at(site, f);
    end_session_wait(site);
}

/// [`end_session`] after `f`: the bounded wait, then the new session.
#[inline(never)]
#[cfg_attr(link_uart, allow(dead_code))]
fn end_session_wait(site: crate::sites::Site) {
    let t0 = crate::hal::TickTimer::now_raw();
    let n0 = crate::status::MOTION_TICKS.load(Ordering::Relaxed);
    loop {
        intake_if_off();
        // Pumped into TX and dropped with it below (one monomorphisation
        // of the pump, flash); TX is cleared only when full, so the pump
        // always has room, and once at the end (`outbox::end_session`).
        let ready = with_link_at(site, |l| {
            if TX.is_full() {
                TX.clear();
            }
            l.ctx.pump(&mut ChannelOutbox::new(&TX));
            l.ctx.ready()
        })
        .unwrap_or(true);
        let ran = crate::status::MOTION_TICKS
            .load(Ordering::Relaxed)
            .wrapping_sub(n0);
        if (ready && (ran >= 2 || MOTION_OFF.load(Ordering::Relaxed)))
            || crate::hal::TickTimer::now_raw().wrapping_sub(t0) > crate::hal::TICK_HZ / 500
        {
            break;
        }
    }
    crate::outbox::end_session(&TX);
}

/// Wakes [`link_work`]: the motion interrupt handed L something (its
/// transmit ring, fault records, H's messages, the eddy probe flush slot).
static LINK_WORK: embassy_sync::signal::Signal<CriticalSectionRawMutex, ()> =
    embassy_sync::signal::Signal::new();

/// Thread mode: L's transmit path (`LinkCtx::pump`: the interrupt's
/// datagrams in ring order, fault records, H's messages) into [`TX`], and
/// L's eddy probe batch flush, woken by the motion interrupt. One pump per
/// lock hold; repeated while [`TX`] has room and something is pending.
pub async fn link_work() {
    loop {
        LINK_WORK.wait().await;
        loop {
            let more = with_link_at(crate::sites::Site::LinkWork, |l| {
                let mut out = ChannelOutbox::new(&TX);
                #[cfg(eddy_probe_bus)]
                l.ctx
                    .flush_eddy_probe_batches(crate::hal::TickTimer::now_raw(), &mut out);
                // Load-cell batches: the same chore slot.
                #[cfg(load_cell)]
                l.ctx
                    .flush_load_cell_batches(crate::hal::TickTimer::now_raw(), &mut out);
                // Accelerometer batches: the same chore slot; the outbox's
                // `grant_stream` keeps the stream to one queued batch.
                #[cfg(accelerometer)]
                l.ctx
                    .flush_accel_batches(&mut l.hal, crate::hal::TickTimer::now_raw(), &mut out);
                l.ctx.pump(&mut out)
            }) == Some(true);
            if !more {
                break;
            }
            // Pending but TX full: wait for room (the transmit task
            // drains it), then pump again.
            if TX.is_full() && crate::outbox::wait_room(&TX).await.is_err() {
                break;
            }
            embassy_futures::yield_now().await;
        }
    }
}

/// Split fw-core's state into the two contexts, store them, apply the
/// boot lock-outs (`lock_outs`, in order: the last is the fault the
/// device holds) and, when `start`, start the motion interrupt.
#[inline(never)]
pub fn install(
    mut hal: BoardHal,
    link_hal: BoardLink,
    cfg: kiseki_fw_core::Config,
    lock_outs: &[Option<Fault>],
    mut syst: SYST,
    start: bool,
) {
    // Called once at boot; a second call (none exists) changes nothing.
    // The halves are never dropped: on the error returns (which cannot
    // happen) they are forgotten, so no drop code is in the image.
    let (Some(sh), Some(m_core), Some(link_slot), Some(ctx_slot)) = (
        SHARED.try_take(),
        M_CORE.try_uninit(),
        LINK_STORE.try_uninit(),
        MOTION_CTX.try_uninit(),
    ) else {
        core::mem::forget((hal, link_hal));
        defmt::error!("motion::install called twice: ignored");
        return;
    };
    // The compiler builds a constructed value on the stack and copies it
    // when its destination is a static. So `Shared` (the segment queues,
    // kilobytes a motor) is built at compile time in its static, every
    // byte zero; each other part is built and stored by its own call,
    // never inlined, and no frame holds two of them: M's core, fw-core's
    // motion context (H's core, a reference to M's, the ports), the link
    // side, then the motion side (the board half and a reference to the
    // context). fw/README.md "Boot stack".
    let m_core = MotionStore::init(m_core, &cfg);
    let (m, l) = kiseki_fw_core::ctx::split_parts(sh, &link_hal, cfg);
    let ctx = store(ctx_slot, || m.into_ctx(m_core));
    let link = store(link_slot, || LinkSide::new(l, link_hal));
    link.ctx.publish_gates(&link.hal);
    // The boot lock-outs, latched on M's context before anything else can
    // reach it (before `MOTION` is ready, so no access can be refused and
    // none can be skipped).
    for f in lock_outs.iter().flatten() {
        ctx.lock_out(&mut hal, *f);
    }
    // Cannot fail (SHARED above refuses a second call).
    if !install_side(ctx, hal) {
        return;
    }
    LINK.lock(|cell| {
        if let Ok(mut g) = cell.try_borrow_mut() {
            *g = Some(link);
        }
    });
    if !start {
        MOTION_OFF.store(true, Ordering::Relaxed);
        defmt::error!("motion interrupt not started (boot check)");
        return;
    }
    // Timed step output: the step event interrupt starts (every motor
    // idle) before the motion interrupt that fills its queues.
    #[cfg(step_event_irq)]
    crate::step_irq::start();
    syst.set_clock_source(SystClkSource::Core);
    syst.set_reload(systick_reload());
    syst.clear_current();
    syst.enable_interrupt();
    syst.enable_counter();
}

/// Thread mode with interrupts masked (bootloader entry): every output of
/// the motion half off. Sound against the motion interrupt: it cannot run
/// inside the critical section, so the cell is free.
pub fn all_off_masked(_cs: &cortex_m::interrupt::CriticalSection) {
    // Refused (cannot happen masked, but never rely on it) or not
    // installed: the register writes that need no state.
    if MOTION.with(|m| m.hal.all_off()).is_none() {
        crate::hal::force_safe_levels();
    }
}

/// Accesses to the motion interrupt's state refused because another was
/// in progress (`IrqCell::refusals`): a second user, a bug; reported by
/// the supervisor.
#[cfg_attr(not(log), allow(dead_code))] // read by the statistics line only
pub fn cell_refusals() -> u8 {
    MOTION.refusals()
}

/// Supervisor checks every [`BEAT_CHECK_TICKS`] board chores (50 ms; the
/// board chore runs every 8th motion tick, `kiseki_fw_core::CHORE_ROTATION`).
const BEAT_CHECK_TICKS: u32 =
    MOTION_HZ / 20 / kiseki_fw_core::chore_spacing(kiseki_fw_core::Chore::Board);

/// `bench-stream`: the fast path of moving ticks by whether a segment
/// started in the tick (served with the statistics).
#[cfg(feature = "bench-stream")]
#[derive(Clone, Copy)]
struct SplitStats {
    start: kiseki_fw_support::tick_guard::CostStats,
    plain: kiseki_fw_support::tick_guard::CostStats,
    start_ticks: u32,
}

#[cfg(feature = "bench-stream")]
impl SplitStats {
    const fn new() -> Self {
        Self {
            start: kiseki_fw_support::tick_guard::CostStats::new(),
            plain: kiseki_fw_support::tick_guard::CostStats::new(),
            start_ticks: 0,
        }
    }
    #[cfg_attr(feature = "bench-lean", allow(dead_code))]
    fn note(&mut self, fast: u32, start: bool) {
        if start {
            self.start.note(fast);
            self.start_ticks = self.start_ticks.wrapping_add(1);
        } else {
            self.plain.note(fast);
        }
    }
    fn fill(&mut self, w: &mut [u32; crate::hal::stat::WORDS]) {
        let v = [
            self.start.take_max(),
            self.start.mean(),
            self.plain.take_max(),
            self.plain.mean(),
            core::mem::take(&mut self.start_ticks),
        ];
        for (i, x) in v.into_iter().enumerate() {
            if let Some(o) = w.get_mut(crate::hal::stat::SPLIT + i) {
                *o = x;
            }
        }
    }
}

/// `slot.write(f())` in a frame of its own (not inlined): the stack
/// temporary of `f`'s value is this frame's, not the caller's ([`install`]).
#[inline(never)]
fn store<T>(slot: &'static mut core::mem::MaybeUninit<T>, f: impl FnOnce() -> T) -> &'static mut T {
    slot.write(f())
}

/// The motion side into [`MOTION`], in a frame of its own (not inlined).
/// `false` when the cell was taken (cannot happen: [`install`] runs once);
/// the side is then forgotten, not dropped (no drop code in the image).
#[inline(never)]
fn install_side(ctx: &'static mut Motion, hal: BoardHal) -> bool {
    let side = MotionSide {
        ctx,
        hal,
        guard: TickGuard::new(),
        watch: None,
        stats_seen: 0,
        #[cfg(feature = "bench-stream")]
        split: SplitStats::new(),
    };
    match MOTION.install(side) {
        Ok(()) => true,
        Err(side) => {
            core::mem::forget(side);
            false
        }
    }
}

impl LinkSide {
    /// Thread mode's side from its share of the split (the driver gates
    /// not yet published).
    #[inline(always)]
    fn new(parts: LinkParts, hal: BoardLink) -> Self {
        Self {
            ctx: parts.into_ctx(),
            hal,
        }
    }
}

impl MotionSide {
    /// The supervisor task stalled (executor stuck): `true` once its beat
    /// has not advanced for `SUPERVISOR_STALL_MS`.
    fn supervisor_stalled(&mut self) -> bool {
        let beat = crate::status::SUPERVISOR_BEAT.load(Ordering::Relaxed);
        let (w, n) = self.watch.get_or_insert((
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
    }

    /// One motion tick's body after the entry note (see [`tick`]).
    #[inline(always)]
    fn run(&mut self, start: u32, site: u8) {
        // Bench analyser: the marker toggles at every motion tick's entry,
        // burst and timed output alike (never in the step event
        // interrupt, whose entry pattern stays as without mirrors).
        #[cfg(step_mirror)]
        crate::hal::mirror_marker_toggle();
        // Timed step output: the event interrupt's busy time at the start
        // (the guard takes its preemptions out of this body's cost).
        #[cfg(step_event_irq)]
        let busy0 = crate::step_irq::PLAY_STATS.busy();
        let (m, hal) = (&mut *self.ctx, &mut self.hal);
        #[cfg(feature = "tick-profile")]
        {
            let now = hal.clock.now();
            hal.profile.begin(start, now);
        }
        hal.set_tick_entry(start);
        #[cfg(not(feature = "bench-lean"))]
        hal.note_tick_entry(start, MOTION_TICK_TICKS, site);
        #[cfg(feature = "bench-lean")]
        let _ = site;
        // Fast path every tick, then one housekeeping item (ksk-2v2n).
        // The board chore is ours: the supervisor-beat check. Everything
        // M and H send goes into the transmit ring; L (thread mode) sends
        // it on (`link_work`).
        #[cfg(all(feature = "bench-stream", not(feature = "bench-lean")))]
        let starts0 = m.segment_starts();
        // precise-dma: the gate and every ring's position checked, the
        // played words cleared, before fw-core renders this tick's
        // samples; a gate closed with motion in flight or a ring out of
        // step latches its lock-out (playback already stopped).
        #[cfg(step_precise_dma)]
        if let Some((code, detail)) = hal.dma_begin(m.motion_hint(), m.locked_out()) {
            step_lock_out(m, hal, code, detail);
        }
        // `MotionCtx::tick` in two parts: the fast path inline (in SRAM
        // with `tick-in-ram`), the chore out of line (flash).
        let now = m.fast_path(hal);
        // Timed step output: held entries out and the pend owed, every
        // tick; lost steps latch.
        #[cfg(step_event_irq)]
        if let Some(lost) = hal.timed_tick_end() {
            steps_lost(m, hal, lost);
        }
        // precise-dma: steps that could not be placed latch
        // `StepRingOverflow`.
        #[cfg(step_precise_dma)]
        if let Some(lost) = hal.dma_tick_end() {
            step_lock_out(m, hal, FaultCode::StepRingOverflow, lost);
        }
        let chore = m.next_chore();
        run_chore(m, hal, chore, now);
        if m.link_due()
            || (cfg!(any(eddy_probe_bus, accelerometer, load_cell))
                && chore == kiseki_fw_core::Chore::EddyProbeFlush)
        {
            LINK_WORK.signal(());
        }
        if chore == kiseki_fw_core::Chore::Board && self.supervisor_stalled() {
            self.ctx.supervisor_lost(&mut self.hal);
        }
        let (m, hal) = (&mut *self.ctx, &mut self.hal);
        #[cfg(not(feature = "bench-lean"))]
        let chore_end = hal.clock.now();
        #[cfg(not(feature = "bench-lean"))]
        let _fast = hal.note_split(start, chore, chore_end);
        #[cfg(all(feature = "bench-stream", not(feature = "bench-lean")))]
        if m.motion_hint() || m.segment_starts() != starts0 {
            self.split.note(_fast, m.segment_starts() != starts0);
        }
        if let Some((motor, steps)) = hal.take_overrun() {
            // All steps were emitted (position is right) but the tick ran
            // long: stop everything. `Late` = "a scheduled action was
            // executed late"; detail = the step count of that sample.
            let tick = hal.clock.now();
            m.raise_fault(
                hal,
                Fault {
                    source: FaultSource::Motor(motor),
                    code: FaultCode::Late,
                    severity: Severity::StopMotion,
                    tick,
                    detail: kiseki_fw_support::step::overrun_detail(steps),
                },
            );
        }
        #[cfg(feature = "panic-test")]
        panic_test(m);
        #[cfg(feature = "slow-tick-test")]
        slow_tick_test(hal, start);
        // The end of the whole body, for the overrun monitor and the guard
        // alike. Timed step output: the end and the event interrupt's busy
        // total are read as a pair, so a handler run after the end is not
        // taken out of this body (a run between the start and `busy0`
        // stays in it: conservative). Both judge the same quantity, the
        // tick's own work (wall time less the handler's preemptions; the
        // handler's share is bounded by construction,
        // `step_interval::g0_timed`, which models the same split); wall
        // time still counts in the guard's 64-tick window rule (the core
        // as a whole keeps a margin). PROPOSED.
        #[cfg(step_event_irq)]
        let (end, busy1) = crate::step_irq::PLAY_STATS.busy_at(crate::hal::TickTimer::now_raw);
        #[cfg(step_event_irq)]
        let preempted = busy1.wrapping_sub(busy0);
        #[cfg(not(step_event_irq))]
        let end = crate::hal::TickTimer::now_raw();
        #[cfg(not(step_event_irq))]
        let preempted = 0;
        let cost = end.wrapping_sub(start);
        hal.note_tick_cost(cost);
        let own = cost.saturating_sub(preempted);
        // `moving` = the fast-path motion hint (an active motor; ksk-2v2n).
        // A queued stream that has not been made active does not count;
        // it can also stay `true` for one tick after the last stream ended.
        let moving = m.motion_hint();
        if hal.note_overrun(own, MOTION_TICK_TICKS, moving) {
            // The tick's own work took longer than its period for
            // `OVERRUN_FAULT_TICKS` ticks in a row while moving: stop
            // motion (`Late`, detail = the own cost in device ticks of the
            // last one; latched once like every StopMotion fault). The
            // guard below acts later and harder, moving or not.
            let tick = hal.clock.now();
            m.raise_fault(
                hal,
                Fault {
                    source: FaultSource::System,
                    code: FaultCode::Late,
                    severity: Severity::StopMotion,
                    tick,
                    detail: own,
                },
            );
        }
        #[cfg(feature = "tick-profile")]
        {
            let now = hal.clock.now();
            hal.profile.mark(crate::hal::PROFILE_PHASES - 1, now);
        }
        if self
            .guard
            .tick_split(start, end, preempted, MOTION_TICK_TICKS)
            == Verdict::Trip
        {
            self.trip(cost);
            return;
        }
        // precise-dma: the gate's retrigger, the last thing in the tick
        // that matters to playback (`gate-stall-test`: not after a stall).
        #[cfg(all(step_precise_dma, feature = "gate-stall-test"))]
        let stalled = crate::precise_dma::stall_test(start, moving);
        #[cfg(all(step_precise_dma, not(feature = "gate-stall-test")))]
        let stalled = false;
        #[cfg(step_precise_dma)]
        if !stalled {
            self.hal.dma_retrigger();
        }
        // A statistics request from thread mode (rare; after the guard's
        // end, so the copy is not in the statistics).
        let (hal, seen) = (&mut self.hal, &mut self.stats_seen);
        let catch_up = self.ctx.catch_up_capped();
        #[cfg(feature = "bench-stream")]
        let split = &mut self.split;
        crate::hal::STATS.serve(seen, |w| {
            hal.fill_stats(w);
            if let Some(x) = w.get_mut(crate::hal::stat::CATCH_UP) {
                *x = catch_up;
            }
            #[cfg(feature = "bench-stream")]
            split.fill(w);
        });
        // `bench-stream`: the body's last statement, for the next entry's
        // lateness split (`BoardHal::note_tick_entry`).
        #[cfg(feature = "bench-stream")]
        hal.note_tick_end(crate::hal::TickTimer::now_raw());
    }

    /// The guard tripped: everything safe first, by register writes that
    /// need nothing from fw-core (heaters, PWM outputs, driver enables, STEP),
    /// then through M (every exposed pin inactive, `TickOverrun` latched,
    /// which stops motion, releases the drivers and disarms the heaters,
    /// and refuses motion, enables and heating until reset), then the tick
    /// body stops for good ([`TICK_HOLD`]).
    fn trip(&mut self, cost: u32) {
        // (Timed step output: `force_safe_levels` stops the step event
        // interrupt first.)
        crate::hal::force_safe_levels();
        TICK_HOLD.trip();
        self.ctx.tick_overrun(&mut self.hal, cost);
        self.hal.all_off();
        crate::hal::force_safe_levels();
        LINK_WORK.signal(());
        defmt::error!(
            "motion tick over budget (8 in a row or the 64-tick window above 7/8; last {} device ticks, period {}): TickOverrun, every output safe, motion interrupt stopped until reset",
            cost,
            MOTION_TICK_TICKS
        );
    }
}

/// Timed step output: the filler could not queue `lost` steps (a full
/// queue holding an entry of the other direction; precise-ring: a full
/// ring, a third sample of a motor in a tick, a sample above `i16::MAX`):
/// the count is wrong, so `InternalError`
/// (`INTERNAL_STEPS_LOST`, low 16 bits the count) is latched like a boot
/// lock-out, which also discards what is pending.
#[cfg(step_event_irq)]
#[cold]
#[inline(never)]
fn steps_lost(m: &mut Motion, hal: &mut BoardHal, lost: u32) {
    let tick = kiseki_fw_core::Clock::now(hal);
    m.lock_out(
        hal,
        Fault {
            source: FaultSource::System,
            code: FaultCode::InternalError,
            severity: Severity::Shutdown,
            tick,
            detail: kiseki_proto::INTERNAL_STEPS_LOST | lost.min(0xFFFF),
        },
    );
    LINK_WORK.signal(());
    defmt::error!(
        "timed step output lost {} steps: InternalError latched, motion refused until reset",
        lost
    );
}

/// precise-dma: playback stopped with motion in flight, a ring out of
/// step, or steps that could not be placed: latch `code` (with `detail`)
/// like a boot lock-out (motion, enables, heating and configuration
/// refused until reset; fw-core also discards what is pending).
#[cfg(step_precise_dma)]
#[cold]
#[inline(never)]
fn step_lock_out(m: &mut Motion, hal: &mut BoardHal, code: FaultCode, detail: u32) {
    let tick = kiseki_fw_core::Clock::now(hal);
    m.lock_out(
        hal,
        Fault {
            source: FaultSource::System,
            code,
            severity: Severity::Shutdown,
            tick,
            detail,
        },
    );
    LINK_WORK.signal(());
    defmt::error!(
        "precise-dma step playback: {=str} (detail {=u32:#x}): locked out, motion refused until reset",
        match code {
            FaultCode::StepGateClosed => "StepGateClosed",
            FaultCode::StepStreamStopped => "StepStreamStopped",
            _ => "StepRingOverflow",
        },
        detail
    );
}

/// H's intake and chore `c` of this tick (`MotionCtx::chore`), out of line:
/// the chores stay in flash while the fast path runs from SRAM
/// (`tick-in-ram`), as `Device::fast_path_busy` did before step 3.
#[inline(never)]
fn run_chore(
    m: &mut Motion,
    hal: &mut BoardHal,
    c: kiseki_fw_core::Chore,
    now: kiseki_proto::Tick,
) {
    m.chore(hal, c, now);
    kiseki_fw_core::Clock::mark(hal, kiseki_fw_core::TickPhase::Chore);
}

/// The motion interrupt's entry state (`kiseki_fw_support::irq_cell::
/// TickHold`): tripped (the guard: the interrupt runs only the liveness
/// counter, the safe levels and M's and H's intake), or a refused tick's
/// fault owed. Written by [`tick`] only (plain store: no CAS on the M0+);
/// read by the supervisor (LED, log) and the statistics.
pub static TICK_HOLD: TickHold = TickHold::new();

/// The guard tripped (until reset).
pub fn tick_tripped() -> bool {
    TICK_HOLD.tripped()
}

/// The fault latched for a refused tick (`InternalError`,
/// `INTERNAL_TICK_REFUSED`, low bits the refusal count): latched like a
/// boot lock-out (motion, enables, heating and configuration refused until
/// reset, link up), so the stream does not go on with the refused tick's
/// steps lost.
#[cold]
#[inline(never)]
fn latch_refused(m: &mut MotionSide, refusals: u8) {
    let tick = m.hal.clock.now();
    m.ctx.lock_out(
        &mut m.hal,
        Fault {
            source: FaultSource::System,
            code: FaultCode::InternalError,
            severity: Severity::Shutdown,
            tick,
            detail: kiseki_proto::INTERNAL_TICK_REFUSED | u32::from(refusals),
        },
    );
    LINK_WORK.signal(());
    defmt::error!(
        "motion tick refused its state ({} refusals, a second user): InternalError latched, motion, enables and heating refused until reset",
        refusals
    );
}

/// One motion tick.
///
/// **Overrun guard** (user requirement, DECIDED 2026-11-28): every tick's
/// body, as TIM2 at handler entry (the first statement) and at its end
/// (after the statistics), goes to a `TickGuard`. It trips after
/// `TRIP_TICKS` ticks in a row costing at least 7/8 of the period, or when
/// the bodies of a 64-tick window cost at least 7/8 of its wall time;
/// moving or not. `MotionSide::trip` then makes everything safe and
/// latches `TickOverrun`; from then on this body is the liveness counter,
/// the safe levels and M's and H's intake only (`MotionCtx::intake_only`,
/// bounded: requests L forwards are still answered, PROPOSED), so thread
/// mode (USB, the supervisor) always gets the core. Late entry is not
/// counted, and TIM2 is frozen in a debug halt. A single tick that never
/// returns is not caught (no second interrupt watches this one): the
/// IWDG, when enabled, resets.
///
/// No lock (ksk-dhie step 3): the interrupt owns M and H ([`MOTION`]);
/// nothing thread mode does can hold it off except a masked section.
fn tick() {
    // First statement: the start of the interrupt body for the cost.
    let start = crate::hal::TickTimer::now_raw();
    // Liveness of this interrupt for the watchdog feed and the
    // supervisor's motion-stall check (`status.rs`): keeps counting after
    // a trip, so the device stays up and reachable.
    crate::status::note_motion_tick();
    // The thread-mode site marked at entry: a hint, not proof of the
    // cause of a late entry.
    let site = crate::sites::current();
    // A refused earlier tick: `latch_refused` first, on this entry (the
    // refused one could not reach M); the body then runs locked out.
    match TICK_HOLD.run(&MOTION, latch_refused, |m| m.run(start, site)) {
        Entry::Ran => {}
        Entry::Refused => {
            // Refused (a second user held the cell; counted for the
            // supervisor, noted for the next tick's fault): this tick's
            // work is skipped, so the outputs go safe by register writes.
            crate::hal::force_safe_levels();
        }
        Entry::Tripped => tripped_tick(),
    }
}

/// A tick after the guard tripped: the outputs are re-forced safe on every
/// tick by register writes (whatever thread mode does), then the intake.
#[cold]
#[inline(never)]
fn tripped_tick() {
    crate::hal::force_safe_levels();
    if MOTION.with(|m| m.ctx.intake_only(&mut m.hal)) == Some(true) {
        LINK_WORK.signal(());
    }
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
fn panic_test(d: &Motion) {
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

/// `refused-tick-test` feature (thread mode, once): take the motion
/// interrupt's state with the interrupt running and hold it for three
/// motion ticks (bounded at 1 ms by TIM2), so those ticks are refused.
#[cfg(feature = "refused-tick-test")]
pub fn refused_tick_test() {
    defmt::warn!("refused-tick-test: thread mode holds the motion state for three ticks");
    let _ = MOTION.with(|_| {
        let t0 = crate::hal::TickTimer::now_raw();
        let n0 = crate::status::MOTION_TICKS.load(Ordering::Relaxed);
        while crate::status::MOTION_TICKS
            .load(Ordering::Relaxed)
            .wrapping_sub(n0)
            < 3
            && crate::hal::TickTimer::now_raw().wrapping_sub(t0) < TICK_HZ / 1000
        {}
    });
}

/// `slow-tick-test` feature: from 5 s after boot (USB is up by then) every
/// tick body spins until it has lasted two periods, as a too-slow fw-core
/// would. The guard must trip within `TRIP_TICKS` ticks; USB stays up and
/// the device answers identify and `kiseki/bootloader/enter`.
#[cfg(feature = "slow-tick-test")]
fn slow_tick_test(hal: &BoardHal, start: u32) {
    let n = crate::status::MOTION_TICKS.load(Ordering::Relaxed);
    if n < 5 * MOTION_HZ {
        return;
    }
    while hal.clock.now().wrapping_sub(start) < 2 * MOTION_TICK_TICKS {}
}
