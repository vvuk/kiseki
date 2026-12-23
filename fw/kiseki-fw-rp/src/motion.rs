// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The motion interrupt and the two execution contexts (`docs/rp2040.md`,
//! "The probe-only device" and "Motors").
//!
//! The same split as the STM32 firmware (`docs/dev/05-firmware-architecture.md`
//! "Execution contexts"): fw-core's [`Shared`] state is split once at boot into
//! `MotionCtx` (M and H), owned by **core 1's SysTick exception** alone
//! ([`MOTION`], an `IrqCell` pinned to core 1: no lock), and `LinkCtx` (L)
//! in core 0's thread mode behind a thread-mode mutex. M's fast path evaluates the motors' segments
//! and emits their steps (burst output, `stepper.rs`); without motors it is
//! the stop group work: the eddy probe trigger check against the latest sample and the
//! group keepalives, then `Triggered`/`GroupStopped` reports; H's rotation
//! runs as on every device (credits, host-loss watch, eddy probe batch flush).
//!
//! SysTick (core 1's own) runs from the core clock (125 MHz) at
//! [`MOTION_HZ`]; the device tick is the system timer (1 MHz, the same
//! crystal), so they do not drift apart. fw-core decides from the device
//! tick, so a late SysTick delays work but loses nothing.
//!
//! Two cores (`docs/rp2040.md`, "Two cores"): core 0 installs [`MOTION`]
//! before it starts core 1 (`core1.rs`), core 1's SysTick is then its only
//! user (the cell checks the core on every access). Everything else the
//! two halves share is fw-core's single-writer words and rings (Release
//! and Acquire), the ADC results (`adc.rs`, one word each), the
//! supervisor's beat and [`MOTION_TICKS`] (counters), and SIO and PWM
//! register writes. The tick takes no lock and no critical section and
//! logs nothing; it wakes thread mode's link work through the doorbell
//! (`core1::ring`).

use crate::core1::MotionCore;
use crate::hal::{LinkHal, MotionHal, TICK_HZ};
use crate::outbox::{ChannelOutbox, TxChannel};
use core::cell::RefCell;
use core::sync::atomic::{AtomicU32, Ordering};
use cortex_m::peripheral::SYST;
use cortex_m::peripheral::syst::SystClkSource;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, ThreadModeRawMutex};
use kiseki_fw_core::{LinkCtx, MotionCtx, MotionStore, Shared};
use kiseki_fw_support::dual_core::RingCount;
use kiseki_fw_support::irq_cell::{Entry, IrqCell, TickHold};
use kiseki_fw_support::stall::StallWatch;
use kiseki_fw_support::tick_guard::{TickGuard, Verdict};
use kiseki_proto::Fault;

/// Core clock (SysTick source).
pub const SYSCLK_HZ: u32 = crate::board::SYSCLK_HZ;

/// Motion tick rate: 10 kHz, as the G0's burst build (impl): the eddy probe
/// trigger check and the housekeeping rotation run at the same rates as
/// on the SKR. With no motors a tick costs a few µs.
pub const MOTION_HZ: u32 = 10_000;

/// Device ticks per motion tick (100 at 1 MHz), reported as
/// `motion_tick_ticks`.
pub const MOTION_TICK_TICKS: u32 = TICK_HZ / MOTION_HZ;

/// SysTick reload for [`MOTION_HZ`] (period = reload + 1 core cycles).
pub const SYSTICK_RELOAD: u32 = SYSCLK_HZ / MOTION_HZ - 1;

const _: () = {
    assert!(TICK_HZ.is_multiple_of(MOTION_HZ) && SYSCLK_HZ.is_multiple_of(MOTION_HZ));
    assert!(SYSTICK_RELOAD < (1 << 24), "SysTick is 24-bit");
};

/// Motors: the board's steppers (`board::MOTOR_COUNT`; 0 on the Eddy USB).
pub const MOTORS: usize = crate::board::MOTOR_COUNT;
/// Segment queue depth per motor: the most a device may advertise (127),
/// as on the STM32 images (48 B per slot, 24 KiB for four motors);
/// fw-core's minimum without motors.
pub const QUEUE_DEPTH: usize = if MOTORS == 0 {
    2
} else {
    kiseki_proto::MAX_QUEUE_DEPTH as usize
};
/// Scheduled pin toggles held at once: none (no host pins; fw-core then
/// compiles the `kiseki/pin/toggle` handler out).
pub const PIN_SLOTS: usize = 0;

/// fw-core's shared state of this build.
pub type KisekiShared = Shared<MOTORS, QUEUE_DEPTH>;
/// The motion interrupt's context (M, H).
pub type Motion = MotionCtx<'static, MOTORS, QUEUE_DEPTH, PIN_SLOTS>;
/// Thread mode's context (L).
pub type Link = LinkCtx<'static, MOTORS, QUEUE_DEPTH, PIN_SLOTS>;

static SHARED: static_cell::StaticCell<KisekiShared> = static_cell::StaticCell::new();
/// M's core (`MotionStore`), built by the split.
static M_CORE: static_cell::StaticCell<MotionStore<MOTORS, QUEUE_DEPTH, PIN_SLOTS>> =
    static_cell::StaticCell::new();

/// What the motion interrupt owns.
pub struct MotionSide {
    ctx: Motion,
    hal: MotionHal,
    /// Overrun guard (`kiseki_fw_support::tick_guard`).
    guard: TickGuard,
    /// The supervisor's beat watch and the ticks since its last check.
    watch: Option<(StallWatch, u32)>,
    /// Doorbell rings skipped while one was pending (`core1::ring`).
    bell: RingCount,
    /// `bench-stream`: the tick's statistics (`tick_stats.rs`).
    #[cfg(feature = "bench-stream")]
    stats: crate::tick_stats::Core1,
    /// `bench-stream` precise-pio: the lock-out the host asked for
    /// (`ks-device halt-test --during-motion`).
    #[cfg(all(feature = "bench-stream", step_precise_pio))]
    provoke: kiseki_fw_support::pio_gate::Provoke,
}

/// Motion ticks between two supervisor beat checks (50 ms).
const BEAT_CHECK_TICKS: u32 = MOTION_HZ / 20;

/// Ticks during whose body XIP (flash) was read at least once, by either
/// core (`docs/rp2040.md`, "Image in SRAM": both run from SRAM, so this
/// stays 0), and the most accesses seen in one tick.
pub static XIP_TICKS: AtomicU32 = AtomicU32::new(0);
/// See [`XIP_TICKS`].
pub static XIP_MAX: AtomicU32 = AtomicU32::new(0);

/// The motion interrupt's state: installed by core 0 before core 1
/// starts, used by core 1's SysTick only (`MotionCore`).
static MOTION: IrqCell<MotionSide, MotionCore> = IrqCell::pinned();

/// The guard tripped, or a refused tick's fault owed (written by core 1's
/// SysTick only; read by the supervisor).
static TICK_HOLD: TickHold = TickHold::new();

/// The overrun guard tripped (the supervisor logs it: the tick logs
/// nothing).
pub fn tick_tripped() -> bool {
    TICK_HOLD.tripped()
}

/// Motion ticks since boot (liveness for the supervisor's watchdog feed;
/// written by core 1's SysTick only).
pub static MOTION_TICKS: AtomicU32 = AtomicU32::new(0);

/// What thread mode owns: L and the board's link half.
pub struct LinkSide {
    /// fw-core's link context.
    pub ctx: Link,
    /// The board's link half.
    pub hal: LinkHal,
}

static LINK: Mutex<ThreadModeRawMutex, RefCell<Option<&'static mut LinkSide>>> =
    Mutex::new(RefCell::new(None));
static LINK_STORE: static_cell::StaticCell<LinkSide> = static_cell::StaticCell::new();

/// Outgoing datagrams (thread mode only).
pub static TX: TxChannel = TxChannel::new();

/// Run `f` on the link side (thread mode). `None` before [`install`].
pub fn with_link<R>(f: impl FnOnce(&mut LinkSide) -> R) -> Option<R> {
    LINK.lock(|cell| {
        // Thread mode only, no await inside, never nested; try_ keeps
        // this panic-free regardless.
        let mut guard = cell.try_borrow_mut().ok()?;
        let l = guard.as_mut()?;
        Some(f(l))
    })
}

/// Pump the motion interrupt's datagrams into [`TX`]; `true` when the
/// next request may be handled (`LinkCtx::ready`).
pub fn link_ready() -> bool {
    with_link(|l| {
        l.ctx.pump(&mut ChannelOutbox::new(&TX));
        l.ctx.ready()
    })
    .unwrap_or(true)
}

/// The host session ended: run `f` (cancel jobs, `host_link_lost`), then
/// let M and H take in what L forwarded, dropping what they answer, for
/// two motion ticks (bounded at 2 ms by the device tick), then start a new
/// session (`outbox::end_session`).
pub fn end_session(f: impl FnOnce(&mut LinkSide)) {
    let _ = with_link(f);
    let t0 = crate::hal::TickTimer::now_raw();
    let n0 = MOTION_TICKS.load(Ordering::Relaxed);
    loop {
        let ready = with_link(|l| {
            if TX.is_full() {
                TX.clear();
            }
            l.ctx.pump(&mut ChannelOutbox::new(&TX));
            l.ctx.ready()
        })
        .unwrap_or(true);
        let ran = MOTION_TICKS.load(Ordering::Relaxed).wrapping_sub(n0);
        if (ready && ran >= 2) || crate::hal::TickTimer::now_raw().wrapping_sub(t0) > TICK_HZ / 500
        {
            break;
        }
    }
    crate::outbox::end_session(&TX);
}

/// Wakes [`link_work`]: signalled on core 0 only (the doorbell's
/// interrupt, `core1.rs`), so its critical section never involves core 1.
static LINK_WORK: embassy_sync::signal::Signal<CriticalSectionRawMutex, ()> =
    embassy_sync::signal::Signal::new();

/// Core 0: wake [`link_work`] (the doorbell's interrupt).
pub fn wake_link() {
    LINK_WORK.signal(());
}

/// Thread mode: L's transmit path and eddy probe batch flush, woken by the
/// motion interrupt's doorbell.
pub async fn link_work() {
    loop {
        LINK_WORK.wait().await;
        loop {
            // The ring is taken in before each pass reads what core 1
            // published: anything published after it rings again
            // (`kiseki_fw_support::dual_core::Doorbell`).
            crate::core1::DOORBELL.take();
            let more = with_link(|l| {
                let mut out = ChannelOutbox::new(&TX);
                #[cfg(eddy_probe_bus)]
                l.ctx
                    .flush_eddy_probe_batches(crate::hal::TickTimer::now_raw(), &mut out);
                l.ctx.pump(&mut out)
            }) == Some(true);
            if !more {
                break;
            }
            if TX.is_full() && crate::outbox::wait_room(&TX).await.is_err() {
                break;
            }
            embassy_futures::yield_now().await;
        }
    }
}

/// Split fw-core's state, store both halves and apply the boot lock-outs
/// (core 0, before core 1 starts: [`start_tick`]). `false` if nothing was
/// installed (called twice).
pub fn install(
    hal: MotionHal,
    link_hal: LinkHal,
    cfg: kiseki_fw_core::Config,
    lock_outs: &[Option<Fault>],
) -> bool {
    let (Some(sh), Some(m_core)) = (SHARED.try_init_with(Shared::new), M_CORE.try_uninit()) else {
        defmt::error!("motion::install called twice: ignored");
        return false;
    };
    let mut link_hal = Some(link_hal);
    let mut hal = Some(hal);
    let mut link = None;
    let installed = MOTION.install_with(|| {
        let lh = link_hal.take().unwrap_or(LinkHal::new([0; 8]));
        let mut h = hal.take().unwrap_or(MotionHal::new([0; 8]));
        let (mut m, l) = kiseki_fw_core::ctx::split(sh, m_core, &lh, cfg);
        for f in lock_outs.iter().flatten() {
            m.lock_out(&mut h, *f);
        }
        link = LINK_STORE.try_init_with(|| LinkSide { ctx: l, hal: lh });
        MotionSide {
            ctx: m,
            hal: h,
            guard: TickGuard::new(),
            watch: None,
            bell: RingCount::new(),
            #[cfg(feature = "bench-stream")]
            stats: crate::tick_stats::Core1::new(),
            #[cfg(all(feature = "bench-stream", step_precise_pio))]
            provoke: kiseki_fw_support::pio_gate::Provoke::new(),
        }
    });
    let (true, Some(link)) = (installed, link) else {
        return false;
    };
    LINK.lock(|cell| {
        if let Ok(mut g) = cell.try_borrow_mut() {
            *g = Some(link);
        }
    });
    true
}

/// Start the motion tick: SysTick of the calling core (core 1, from its
/// entry in `core1.rs`), at its reset priority 0.
pub fn start_tick(mut syst: SYST) {
    syst.set_clock_source(SystClkSource::Core);
    syst.set_reload(SYSTICK_RELOAD);
    syst.clear_current();
    syst.enable_interrupt();
    syst.enable_counter();
}

impl MotionSide {
    /// The supervisor task stalled (executor stuck): `true` once its beat
    /// has not advanced for `SUPERVISOR_STALL_MS` (checked every 50 ms).
    fn supervisor_stalled(&mut self) -> bool {
        let beat = crate::status::SUPERVISOR_BEAT.load(Ordering::Relaxed);
        let (w, n) = self.watch.get_or_insert((
            StallWatch::new(beat, kiseki_fw_support::stall::SUPERVISOR_STALL_MS),
            0,
        ));
        *n = n.wrapping_add(1);
        if *n < BEAT_CHECK_TICKS {
            return false;
        }
        *n = 0;
        w.check(beat, 1000 / 20)
    }

    /// One tick's body: fw-core's tick (fast path, one chore), the wake
    /// of L, the supervisor's beat, then the overrun guard.
    fn run(&mut self, start: u32) {
        // precise-pio: arm, or the FIFOs' flags and levels (`pio_step.rs`).
        #[cfg(step_precise_pio)]
        self.hal.steps.begin(start);
        let done = self.ctx.tick(&mut self.hal);
        // precise-pio: every state machine filled up to its horizon, which
        // depends on whether its motor has a stream running or queued.
        // fw-core's accessors read per motor inside the fill loop; `busy`
        // matters only for a motor without a next sample
        // (`pio_run::Encoder::horizon`): asked only then (two barriers).
        #[cfg(step_precise_pio)]
        {
            let ctx = &self.ctx;
            self.hal
                .steps
                .end(|i| ctx.next_sample(i), |i| ctx.motor_busy(i));
        }
        if done.link || done.chore == kiseki_fw_core::Chore::EddyProbeFlush {
            crate::core1::ring(&mut self.bell);
        }
        #[cfg(motors)]
        self.step_faults(start);
        if self.supervisor_stalled() {
            self.ctx.supervisor_lost(&mut self.hal);
            crate::core1::ring(&mut self.bell);
        }
        #[cfg(feature = "bench-stream")]
        self.note_stats(done.chore);
        let end = crate::hal::TickTimer::now_raw();
        if self.guard.tick_split(start, end, 0, MOTION_TICK_TICKS) == Verdict::Trip {
            crate::safe::force_recoverable();
            TICK_HOLD.trip();
            self.ctx
                .tick_overrun(&mut self.hal, end.wrapping_sub(start));
            crate::safe::force_recoverable();
            crate::core1::ring(&mut self.bell);
        }
    }
}

#[cfg(feature = "bench-stream")]
impl MotionSide {
    /// `bench-stream`: this tick into the statistics, a snapshot served
    /// if core 0 asked (`tick_stats.rs`). Out of line: inlined, its
    /// registers would change how the compiler lays out the rest of the
    /// tick (a jump table's address spilled to the stack, which
    /// `fw/check-rp-ram.sh` cannot follow).
    #[inline(never)]
    fn note_stats(&mut self, chore: kiseki_fw_core::Chore) {
        #[cfg(motors)]
        let overruns = self.hal.steps.overrun_mon.singles;
        #[cfg(not(motors))]
        let overruns = 0;
        // precise-pio: the output's own work this tick (begin, every
        // sample's encode and FIFO writes, the end's fill) and counters.
        #[cfg(step_precise_pio)]
        if let Some(c) = self.hal.steps.work() {
            self.stats.note_step(c);
        }
        self.stats.tick(
            chore,
            self.ctx.segment_starts(),
            self.ctx.motion_hint(),
            overruns,
            self.ctx.catch_up_capped(),
            #[cfg(step_precise_pio)]
            || Some(self.hal.steps.counters()),
        );
    }
}

#[cfg(motors)]
impl MotionSide {
    /// The burst output's two `Late` faults, as on the STM32 burst images
    /// (`StopMotion`): a sample above `MAX_STEPS_PER_TICK` (emitted in
    /// full, position exact; detail = its step count), and
    /// `OVERRUN_FAULT_TICKS` motion ticks in a row longer than their period
    /// while a motor moves (detail = the last one's cost in device ticks).
    /// The guard (`TickGuard`, after this) acts later and harder.
    fn step_faults(&mut self, start: u32) {
        use kiseki_proto::{FaultCode, FaultSource, Severity};
        let (m, hal) = (&mut self.ctx, &mut self.hal);
        // precise-pio: steps fw-core counted that never reached a machine
        // (no FIFO room, the output stopped by a force, a TXOVER): the
        // count is wrong, so `InternalError` is latched like a boot
        // lock-out (as the STM32 timed outputs).
        #[cfg(step_precise_pio)]
        if let Some(lost) = hal.steps.take_lost() {
            steps_lost(m, hal, lost);
            crate::core1::ring(&mut self.bell);
        }
        // precise-pio: a run written overdue (the stream's delay carried
        // past `pio_run::LATE_STOP_US`, from repeated slips or a late
        // start): `Late`, an ordinary stop, so every step handed over
        // still plays and the position stays exact; the late limit (the
        // dead-man's bound) is counted from the newest window, not this
        // run's own.
        #[cfg(step_precise_pio)]
        if let Some((motor, us)) = hal.steps.take_overdue() {
            overdue_late(m, hal, motor, us);
            crate::core1::ring(&mut self.bell);
        }
        // Bench precise-pio: the lock-out the host asked for, during
        // motor 0's move (the exact halt by a fault on real motion).
        #[cfg(all(feature = "bench-stream", step_precise_pio))]
        {
            use crate::pio_step::bench;
            let asked = bench::get(&bench::REQUESTED) != 0;
            let written = hal.steps.written();
            if self
                .provoke
                .tick(asked, written, m.next_sample(0).is_some())
            {
                bench_lock_out(m, hal);
                bench::set(&bench::FIRED, 1);
                crate::core1::ring(&mut self.bell);
            }
        }
        if let Some((motor, steps)) = hal.steps.take_overrun() {
            let tick = crate::hal::TickTimer::now_raw();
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
            crate::core1::ring(&mut self.bell);
        }
        let now = crate::hal::TickTimer::now_raw();
        let cost = now.wrapping_sub(start);
        let moving = m.motion_hint();
        if hal.steps.overrun_mon.tick(cost, MOTION_TICK_TICKS, moving) {
            m.raise_fault(
                hal,
                Fault {
                    source: FaultSource::System,
                    code: FaultCode::Late,
                    severity: Severity::StopMotion,
                    tick: now,
                    detail: cost,
                },
            );
            crate::core1::ring(&mut self.bell);
        }
    }
}

/// precise-pio: steps lost (`MotionSide::step_faults`): `InternalError`
/// with `INTERNAL_STEPS_LOST` and the count (low 16 bits, saturated),
/// latched like a boot lock-out, which also halts the output.
#[cfg(step_precise_pio)]
#[cold]
#[inline(never)]
fn steps_lost(m: &mut Motion, hal: &mut crate::hal::MotionHal, lost: u32) {
    let tick = kiseki_fw_core::Clock::now(hal);
    m.lock_out(
        hal,
        Fault {
            source: kiseki_proto::FaultSource::System,
            code: kiseki_proto::FaultCode::InternalError,
            severity: kiseki_proto::Severity::Shutdown,
            tick,
            detail: kiseki_proto::INTERNAL_STEPS_LOST | lost.min(0xFFFF),
        },
    );
}

/// precise-pio: a run written overdue (`MotionSide::step_faults`): `Late`
/// (`StopMotion`) from the motor, `detail` = `pio_run::LATE_DETAIL_OVERDUE`
/// with the microseconds its last step came after its window's end (low 16
/// bits, saturated).
#[cfg(step_precise_pio)]
#[cold]
#[inline(never)]
fn overdue_late(m: &mut Motion, hal: &mut crate::hal::MotionHal, motor: u8, us: u32) {
    let tick = kiseki_fw_core::Clock::now(hal);
    m.raise_fault(
        hal,
        Fault {
            source: kiseki_proto::FaultSource::Motor(motor),
            code: kiseki_proto::FaultCode::Late,
            severity: kiseki_proto::Severity::StopMotion,
            tick,
            detail: kiseki_fw_support::pio_run::LATE_DETAIL_OVERDUE | us.min(0xFFFF),
        },
    );
}

/// Bench precise-pio: the lock-out `ks-device halt-test --during-motion`
/// asks for (`InternalError` with `INTERNAL_BENCH_LOCKOUT`), latched like
/// a boot lock-out, which halts the output exactly.
#[cfg(all(feature = "bench-stream", step_precise_pio))]
#[cold]
#[inline(never)]
fn bench_lock_out(m: &mut Motion, hal: &mut crate::hal::MotionHal) {
    let tick = kiseki_fw_core::Clock::now(hal);
    m.lock_out(
        hal,
        Fault {
            source: kiseki_proto::FaultSource::System,
            code: kiseki_proto::FaultCode::InternalError,
            severity: kiseki_proto::Severity::Shutdown,
            tick,
            detail: kiseki_proto::INTERNAL_BENCH_LOCKOUT,
        },
    );
}

/// A refused earlier tick: latched as `InternalError` like a boot lock-out.
#[cold]
#[inline(never)]
fn latch_refused(m: &mut MotionSide, refusals: u8) {
    let tick = kiseki_fw_core::Clock::now(&m.hal);
    m.ctx.lock_out(
        &mut m.hal,
        Fault {
            source: kiseki_proto::FaultSource::System,
            code: kiseki_proto::FaultCode::InternalError,
            severity: kiseki_proto::Severity::Shutdown,
            tick,
            detail: kiseki_proto::INTERNAL_TICK_REFUSED | u32::from(refusals),
        },
    );
    crate::core1::ring(&mut m.bell);
}

/// SysTick entries on a core other than core 1 (never: only core 1
/// enables its SysTick; the vector table is shared, so the handler checks).
/// Nothing reports it: it is read over SWD (probe-rs) when a SysTick on
/// core 0 is suspected, as `XIP_TICKS` can be.
pub static WRONG_CORE_TICKS: AtomicU32 = AtomicU32::new(0);

#[cortex_m_rt::exception]
fn SysTick() {
    // The vector table is shared by both cores: a SysTick on core 0 (its
    // own SysTick is never started) touches nothing but this count. The
    // motion state would refuse it anyway (pinned to core 1).
    if crate::core1::current() != 1 {
        WRONG_CORE_TICKS.store(
            WRONG_CORE_TICKS.load(Ordering::Relaxed).wrapping_add(1),
            Ordering::Relaxed,
        );
        return;
    }
    let start = crate::hal::TickTimer::now_raw();
    // `bench-stream`: the body's start for the statistics (SysTick's
    // current value with `start`).
    #[cfg(feature = "bench-stream")]
    crate::tick_stats::entry(start);
    // The analyser's motion-tick marker (`step-mirror`), if any.
    #[cfg(step_mirror)]
    crate::stepper::toggle_marker();
    // XIP accesses during the body (RP2040 datasheet 2.6.3, CTR_ACC,
    // printed p. 128: saturating, cleared by any write). The counter is the
    // XIP block's, so it counts both cores' accesses in this window; both
    // run from SRAM, so any count is a defect on one of them.
    let xip = embassy_rp::pac::XIP_CTRL;
    xip.ctr_acc().write_value(0);
    // Only this interrupt writes it: plain load and store (no RMW on the M0+).
    MOTION_TICKS.store(
        MOTION_TICKS.load(Ordering::Relaxed).wrapping_add(1),
        Ordering::Relaxed,
    );
    match TICK_HOLD.run(&MOTION, latch_refused, |m| m.run(start)) {
        Entry::Ran | Entry::Refused => {}
        Entry::Tripped => {
            // Locked out for good: the levels again every period.
            crate::safe::force_recoverable();
            let _ = MOTION.with(|m| {
                if m.ctx.intake_only(&mut m.hal) {
                    crate::core1::ring(&mut m.bell);
                }
            });
        }
    }
    let n = xip.ctr_acc().read();
    if n != 0 {
        // Only this interrupt writes them: plain load and store.
        XIP_TICKS.store(
            XIP_TICKS.load(Ordering::Relaxed).wrapping_add(1),
            Ordering::Relaxed,
        );
        if n > XIP_MAX.load(Ordering::Relaxed) {
            XIP_MAX.store(n, Ordering::Relaxed);
        }
    }
    // `bench-stream`: the body's end for the statistics, the last
    // statement.
    #[cfg(feature = "bench-stream")]
    crate::tick_stats::exit();
}
