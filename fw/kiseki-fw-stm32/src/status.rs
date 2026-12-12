// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Supervisor: independent watchdog, status LED patterns, reset cause.
//!
//! The IWDG is started by [`start_watchdog`] as the very first thing in
//! `main`, before `embassy_stm32::init` (it runs from the LSI, independent
//! of the system clocks), so a hang during init, e.g. embassy-stm32's
//! unbounded wait for HSE ready on a dead crystal, also resets. `main`
//! feeds it ([`feed`]) after init and before the tasks start; from then
//! on only the supervisor task feeds it.
//!
//! **Watchdog (IWDG, ksk-898b).** Two things must be alive for the board to
//! be safe: the motion interrupt (SysTick, which steps motors and runs
//! fw-core's host-loss timer) and the thread-mode executor (USB, driver bus,
//! this task). The IWDG is fed only here, in an executor task, and only if
//! the motion interrupt advanced [`MOTION_TICKS`] since the last feed:
//!
//! * executor hung (a task spinning, a deadlock in a critical section, a
//!   HardFault or a panic: their handlers spin) -> no feed -> reset;
//! * motion interrupt dead while the executor runs (SysTick stopped) ->
//!   counter frozen -> no feed -> reset;
//! * Embassy's time driver (TIM4 on the G0B1, TIM3 on the H723) dead -> this task never wakes -> reset.
//!
//! Timeout [`WATCHDOG_TIMEOUT_MS`] = 500 ms against a feed every
//! [`PERIOD_MS`] = 50 ms. Nothing legitimate blocks the executor for long:
//! link lock (`motion::with_link`, which no longer holds the motion tick
//! off) is held for at most one `LinkCtx::handle` (tens of microseconds); the driver bus UART,
//! USB enumeration and transfers are `await`s, not busy-waits. The reboot
//! into Katapult resets right away (inside one critical section). 500 ms
//! is short enough that a hang ends well before a heater could matter
//! (heaters are held off by this image anyway) and long enough to survive
//! LSI tolerance (nominal 32 kHz; embassy computes from 32 kHz).
//!
//! **Status LED patterns** (firmware-owned, never a host pin; user
//! decisions 2026-11-26, 2026-12-06; timing in
//! `kiseki_fw_support::status_led`). The plain slow blink (1 s on / 1 s
//! off) means normal operation; every other pattern, the fast blink
//! included, means an irregular state. "N flashes" are 100 ms on, 100 ms
//! apart, then 1 s dark. Highest priority first:
//!
//! * motion tick overrun guard tripped (`TickOverrun`, until reset):
//!   3 flashes;
//! * a boot check failed (`BootCheck`, until reset; clocks, tick timer
//!   clock, USB supply): 5 flashes;
//! * interrupt priorities wrong (`InterruptPriority`, until reset):
//!   4 flashes;
//! * fault latched: fast blink, 100 ms on / 100 ms off;
//! * host connected (USB port open and the host spoke within the host-loss
//!   timeout): slow blink, 1 s on / 1 s off; the bench image
//!   (`bench-stream`) instead: a 300 ms flash, a 100 ms flash 200 ms
//!   later, then 1 s dark;
//! * no host: 2 flashes;
//! * panic: steady on (panic handler), then the watchdog resets the chip;
//! * hang: frozen in whatever state, then the watchdog resets the chip;
//! * reboot into the bootloader: off.

use crate::{boot, motion};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use embassy_time::Timer;
use kiseki_fw_support::status_led::{Blinker, Pattern, STEP_MS};
use kiseki_proto::ResetCause;

/// Supervisor period, one status LED step.
pub const PERIOD_MS: u64 = STEP_MS;

/// Supervisor periods per second.
const PERIODS_PER_S: u32 = (1000 / PERIOD_MS) as u32;

/// IWDG timeout. PROPOSED (docs/decisions.md).
pub const WATCHDOG_TIMEOUT_MS: u32 = 500;

/// Start the IWDG ([`WATCHDOG_TIMEOUT_MS`], frozen while a debug probe
/// halts the core; cannot be undone): `chip::start_watchdog`.
pub fn start_watchdog() {
    crate::chip::start_watchdog();
}

/// Reload the IWDG counter.
pub fn feed() {
    crate::chip::feed();
}

/// Motion ticks run, incremented by the motion interrupt only (plain
/// load/store: Cortex-M0+ has no read-modify-write atomics, and nothing
/// else writes it).
pub static MOTION_TICKS: AtomicU32 = AtomicU32::new(0);

/// Supervisor loops run, incremented by this task only; the motion
/// interrupt watches it (`kiseki_fw_support::stall`, layer 2 of the
/// heater safety: a stuck executor turns the heaters off).
pub static SUPERVISOR_BEAT: AtomicU32 = AtomicU32::new(0);

/// Called from the motion interrupt once per tick.
pub fn note_motion_tick() {
    let n = MOTION_TICKS.load(Ordering::Relaxed);
    MOTION_TICKS.store(n.wrapping_add(1), Ordering::Relaxed);
}

/// Read and clear the reset flags (the next boot reports only its own
/// cause): `chip::take_reset_cause`.
pub fn take_reset_cause() -> ResetCause {
    crate::chip::take_reset_cause()
}

/// The LED pattern for the device's state, highest priority first.
fn pattern(overrun: bool, boot: bool, prio: bool, fault: bool, host: bool) -> Pattern {
    if overrun {
        Pattern::OVERRUN
    } else if boot {
        Pattern::BOOT_CHECK
    } else if prio {
        Pattern::PRIORITIES
    } else if fault {
        Pattern::Fault
    } else if !host {
        Pattern::NO_HOST
    } else if cfg!(feature = "bench-stream") {
        Pattern::Bench
    } else if crate::board::STATUS_LED_STEADY {
        Pattern::Steady
    } else {
        Pattern::Normal
    }
}

/// A boot check failed (`kiseki_fw_support::boot_check`): set once at
/// boot, never cleared; the device is locked out ([`boot_fault`]).
pub static BOOT_CHECK: AtomicBool = AtomicBool::new(false);

/// The lock-out fault for a failed boot check.
pub fn boot_fault(f: &kiseki_fw_support::boot_check::Fail) -> kiseki_proto::Fault {
    kiseki_proto::Fault {
        source: kiseki_proto::FaultSource::System,
        code: kiseki_proto::FaultCode::BootCheck,
        severity: kiseki_proto::Severity::Shutdown,
        tick: crate::hal::TickTimer::now_raw(),
        detail: f.detail(),
    }
}

/// The interrupt priorities failed a check (or could not be checked):
/// set once, never cleared; the device is locked out
/// ([`priority_fault`]).
pub static PRIO_WRONG: AtomicBool = AtomicBool::new(false);

/// Log the priority read-back `r` (`None`: the core peripherals were not
/// available, so neither the sweep nor the check ran) at check `when`;
/// on a failure set [`PRIO_WRONG`]. True if the scheme holds.
pub fn check_priorities(when: &str, r: Option<&kiseki_fw_support::irq_prio::Readback>) -> bool {
    let Some(r) = r else {
        defmt::error!(
            "interrupt priorities ({}): not set or checked (no core peripherals): device locked out",
            when
        );
        PRIO_WRONG.store(true, Ordering::Relaxed);
        return false;
    };
    defmt::info!(
        "interrupt priorities read back ({}, levels of {}): SysTick {} (want {}), NVIC lines 0..{} min {} max {} ({} not at their level, step events line {}; first {})",
        when,
        1u8 << crate::chip::PRIO_BITS,
        r.systick,
        r.scheme.systick,
        r.lines,
        r.lines_min,
        r.lines_max,
        r.wrong,
        r.scheme.event_line.map(|l| l.0),
        r.first_wrong
    );
    if r.ok() {
        return true;
    }
    defmt::error!(
        "interrupt priorities ({}) differ from the scheme (burst: SysTick 0, every NVIC line 2; timed step output: TIM2 0, SysTick 1, the rest 2): InterruptPriority latched, motion, enables and heating refused until reset; link stays up",
        when
    );
    PRIO_WRONG.store(true, Ordering::Relaxed);
    false
}

/// The lock-out fault for a failed priority check.
pub fn priority_fault(r: Option<&kiseki_fw_support::irq_prio::Readback>) -> kiseki_proto::Fault {
    kiseki_proto::Fault {
        source: kiseki_proto::FaultSource::System,
        code: kiseki_proto::FaultCode::InterruptPriority,
        severity: kiseki_proto::Severity::Shutdown,
        tick: crate::hal::TickTimer::now_raw(),
        detail: kiseki_fw_support::irq_prio::fault_detail(r),
    }
}

/// Seconds (counted from 1) after start at which the priorities are
/// checked again: by then the link, the buses and the eddy probe have created
/// their drivers (each does so on its task's first poll).
const PRIO_RECHECK_SECONDS: u32 = 2;

/// The supervisor task: never returns. `watchdog`: the IWDG was started
/// ([`start_watchdog`]); feed it.
pub async fn run(watchdog: bool, mut nvic: Option<cortex_m::peripheral::NVIC>) -> ! {
    let mut seen = MOTION_TICKS.load(Ordering::Relaxed);
    // Layer 2: motion tick stalled (SysTick dead, fw-core wedged): the
    // heater PWM and every device check have stopped with the pins as they
    // were; force the safe levels from here, on every period.
    let mut motion =
        kiseki_fw_support::stall::StallWatch::new(seen, kiseki_fw_support::stall::MOTION_STALL_MS);
    let mut forced = false;
    let mut led = Blinker::default();
    // The once-a-second work: `period` counts supervisor periods within a
    // second, independent of the LED's frames.
    let mut period: u32 = 0;
    let mut seconds: u32 = 0;
    #[cfg(any(feature = "watchdog-test", feature = "stack-overflow-test"))]
    let mut test_ms: u64 = 0;
    loop {
        let now = MOTION_TICKS.load(Ordering::Relaxed);
        let b = SUPERVISOR_BEAT.load(Ordering::Relaxed);
        SUPERVISOR_BEAT.store(b.wrapping_add(1), Ordering::Relaxed);
        if motion.check(now, PERIOD_MS as u32) {
            crate::hal::force_safe_levels();
            if !forced {
                defmt::error!("motion tick stalled: heaters, PWM outputs and drivers forced off");
                forced = true;
            }
            // Latch `MotionStalled` (disarms every heater, raised once): if
            // the tick resumes, nothing heats until the host clears and
            // re-arms; fw-core re-asserts every output level itself.
            motion::with_link_at(crate::sites::Site::Supervisor, |l| {
                l.ctx.motion_stalled(&mut l.hal)
            });
        } else {
            forced = false;
        }
        // Feed only if the motion interrupt ran since the last feed.
        if now != seen && watchdog {
            feed();
        }
        seen = now;

        let session = crate::link::session_open();
        let state = motion::with_link_at(crate::sites::Site::Supervisor, |l| {
            let reboot = l.ctx.bootloader_pending();
            let fault = l.ctx.fault().is_some() || l.ctx.locked_out();
            let host = session && l.ctx.host_active();
            let overrun = motion::tick_tripped();
            let prio = PRIO_WRONG.load(Ordering::Relaxed);
            let boot = BOOT_CHECK.load(Ordering::Relaxed);
            let on = !reboot && led.next(pattern(overrun, boot, prio, fault, host));
            l.hal.set_status(on);
            (reboot, period == 0)
        });
        if let Some((reboot, second)) = state {
            if second {
                seconds = seconds.wrapping_add(1);
                if seconds >= PRIO_RECHECK_SECONDS
                    && let Some(n) = nvic.take()
                {
                    let r = crate::chip::read_priorities(&n);
                    if !check_priorities("after start", Some(&r)) {
                        let f = priority_fault(Some(&r));
                        // Forwarded to M (latched on its next tick); a
                        // full command queue is retried next second.
                        if motion::with_link_at(crate::sites::Site::Supervisor, |l| {
                            l.ctx.lock_out(f)
                        }) == Some(false)
                        {
                            nvic = Some(n);
                        }
                    }
                }
                #[cfg(log)]
                if seconds.is_multiple_of(10) {
                    log_stats();
                }
            }
            if reboot {
                // `kiseki/bootloader/enter` accepted: fw-core has halted and
                // released the drivers; the reply is queued. Give it time to
                // leave, then reset (bounded: the delay, then no return).
                Timer::after_millis(u64::from(kiseki_fw_core::BOOTLOADER_REBOOT_DELAY_MS)).await;
                if watchdog {
                    feed();
                }
                boot::reboot_to_bootloader();
            }
        }

        #[cfg(feature = "refused-tick-test")]
        if seconds == 5 && period == 0 {
            motion::refused_tick_test();
        }

        #[cfg(feature = "watchdog-test")]
        {
            test_ms = test_ms.saturating_add(PERIOD_MS);
            if test_ms >= 10_000 {
                defmt::warn!("watchdog-test: hanging the executor (SysTick keeps running)");
                watchdog_test_hang();
            }
        }

        #[cfg(all(
            feature = "stack-overflow-test",
            not(feature = "stack-overflow-large-test")
        ))]
        {
            test_ms = test_ms.saturating_add(PERIOD_MS);
            if test_ms >= 10_000 {
                defmt::warn!(
                    "stack-overflow-test: recursing in thread mode until the stack overflows"
                );
                let n = stack_overflow_test(0);
                defmt::error!("stack-overflow-test: returned ({=u32})", n);
            }
        }

        #[cfg(feature = "stack-overflow-large-test")]
        {
            test_ms = test_ms.saturating_add(PERIOD_MS);
            if test_ms >= 10_000 {
                defmt::warn!(
                    "stack-overflow-large-test: descending to the bottom of the stack, then one {=u32}-byte frame",
                    LARGE_TEST_WORDS as u32 * 4
                );
                let (frame, written) =
                    cortex_m::interrupt::free(|_| stack_overflow_test_descend(0));
                // Reached only when no write below the SRAM faulted.
                defmt::error!(
                    "stack-overflow-large-test: returned: frame at {=u32:#010x}, {=u32} of {=u32} words written (each the frame's address), no fault",
                    frame,
                    written,
                    LARGE_TEST_WORDS as u32
                );
            }
        }

        period = (period + 1) % PERIODS_PER_S;
        Timer::after_millis(PERIOD_MS).await;
    }
}

/// Every 10 s: the motion tick statistics (maximum since the last log and
/// running mean, device ticks of 125 ns): whole body, fast path, each
/// housekeeping item, entry lateness with the thread-mode site marked at
/// the worst entry, the longest device-lock hold per site. Read under the
/// lock, logged after it; the log lines are marked as the `log` site
/// (kept for the hardware check that a line no longer delays the motion
/// interrupt: `logger.rs` masks interrupts only for a few instructions).
/// Compiled out when logging is off (`log "off"`): nothing of it
/// links and the motion state is not read just to format it.
#[cfg(log)]
fn log_stats() {
    // A fresh snapshot of the motion interrupt's statistics (it serves it
    // on its next tick, `hal::STATS`), the thread-mode maxima from the
    // link side; logged after.
    #[cfg(not(feature = "bench-stream"))]
    let Some((st, hold)) = motion::with_link_at(crate::sites::Site::Supervisor, |l| {
        (crate::hal::take_stats(), l.hal.take_handle_hold())
    }) else {
        return;
    };
    #[cfg(not(feature = "bench-stream"))]
    let holds = crate::sites::take_holds();
    #[cfg(not(feature = "bench-stream"))]
    let ((cost, mean), (late, late_site), split, overruns, _st) =
        (st.tick, st.late, (st.fast, st.chores), st.overruns, st);
    // `bench-stream`: the log's own window (`hal::Window`);
    // `kiseki/system/timing` reads the same maxima through its own.
    #[cfg(feature = "bench-stream")]
    let Some((((cost, mean), (late, late_site, hold), split, overruns, holds), (_st, _bursts))) =
        motion::with_link_at(crate::sites::Site::Supervisor, |l| {
            let (w, st) = l.hal.take_log_window();
            let mut c = [(0, 0); kiseki_fw_core::Chore::COUNT];
            for ((o, mx), mn) in c.iter_mut().zip(w.chores).zip(st.chores) {
                *o = (mx, mn.1);
            }
            (
                (
                    (w.tick, st.tick.1),
                    (w.late, w.late_site, w.handle),
                    ((w.fast, st.fast.1), c),
                    st.overruns,
                    w.holds,
                ),
                (st, (w.emits_max, w.doubles)),
            )
        })
    else {
        return;
    };
    let prev = crate::sites::enter(crate::sites::Site::Log);
    let refused = motion::cell_refusals();
    if refused != 0 {
        // A second user of the motion interrupt's state (a bug): its work
        // was skipped (the interrupt then forced the outputs safe).
        defmt::error!(
            "motion interrupt state refused {} accesses (a second user; work skipped)",
            refused
        );
    }
    if motion::tick_tripped() {
        defmt::error!(
            "motion tick overrun guard tripped (TickOverrun): motion interrupt runs only the liveness counter until reset"
        );
    } else {
        defmt::info!(
            "motion tick cost max {} typical {} device ticks (period {}), overrunning ticks while moving {}, motor ticks behind after the catch-up cap {}",
            cost,
            mean,
            motion::MOTION_TICK_TICKS,
            overruns,
            _st.catch_up
        );
        let ((fmax, fmean), c) = split;
        defmt::info!(
            "tick split max/typical: fast {}/{}, thermal {}/{}, credits {}/{}, host-watch {}/{}, sensors {}/{}, eddy-probe-flush {}/{}, board {}/{}",
            fmax,
            fmean,
            c[0].0,
            c[0].1,
            c[1].0,
            c[1].1,
            c[2].0,
            c[2].1,
            c[3].0,
            c[3].1,
            c[4].0,
            c[4].1,
            c[5].0,
            c[5].1
        );
    }
    defmt::info!(
        "max entry lateness {} device ticks (site {}), longest LinkCtx::handle (CAN) {}; link work max (no longer holds the motion tick): usb-handle {} can-handle {} driver-bus {} socket-bus {} eddy probe {} supervisor {} link-work {} other {}; log lines dropped {}",
        late,
        crate::sites::name(late_site),
        hold,
        holds[1],
        holds[2],
        holds[3],
        holds[4],
        holds[5],
        holds[6],
        holds[8],
        holds[9],
        crate::logger::dropped_total()
    );
    #[cfg(feature = "bench-stream")]
    defmt::info!(
        "burst ticks: most emits in one tick {}, ticks with a motor stepping twice {}",
        _bursts.0,
        _bursts.1
    );
    // The bench image reads these through its windows (`hal::Window`).
    #[cfg(not(feature = "bench-stream"))]
    let (seg_hold, seg_work) = crate::sites::take_segment();
    #[cfg(not(feature = "bench-stream"))]
    defmt::info!(
        "segment requests: handle max {} device ticks, work before it max {}",
        seg_hold,
        seg_work
    );
    #[cfg(feature = "tick-profile")]
    log_profile(&_st);
    #[cfg(feature = "log-flood-test")]
    for i in 0..200u32 {
        defmt::info!("log-flood-test: thread line {=u32} of a 200-line burst", i);
    }
    crate::sites::leave(prev, crate::sites::Site::Log, 0);
}

/// `tick-profile` feature: per-phase maximum (since the last log) and
/// running mean of the motion tick, in device ticks (125 ns).
#[cfg(feature = "tick-profile")]
fn log_profile(st: &crate::hal::Stats) {
    let phases = Some(st.profile);
    if let Some(phases) = phases {
        for (name, (max, mean)) in crate::hal::PROFILE_NAMES.iter().zip(phases) {
            defmt::info!(
                "tick-profile {}: max {} typical {} device ticks",
                name,
                max,
                mean
            );
        }
    }
}

/// `watchdog-test` feature: spin in thread mode forever with interrupts
/// enabled, i.e. an executor hang while the motion interrupt stays alive.
/// The IWDG must reset the chip ~0.5 s later.
#[cfg(feature = "watchdog-test")]
fn watchdog_test_hang() -> ! {
    loop {
        cortex_m::asm::nop();
    }
}

/// `stack-overflow-test` feature: recurse with 256 bytes a frame until the
/// stack runs off the bottom of the SRAM (K-618; on the H7 the bottom of
/// the DTCM, K-665). Only where the stack is below the statics: elsewhere
/// it would write over them.
#[cfg(all(
    feature = "stack-overflow-test",
    not(feature = "stack-overflow-large-test")
))]
#[inline(never)]
#[allow(unconditional_recursion)]
fn stack_overflow_test(depth: u32) -> u32 {
    let frame = core::hint::black_box([depth; 64]);
    stack_overflow_test(depth.wrapping_add(1)).wrapping_add(frame[(depth % 64) as usize])
}

/// `stack-overflow-large-test`: words in [`stack_overflow_test_large`]'s
/// frame (3 KiB, more than the 2032 reserved bytes below the SRAM).
#[cfg(feature = "stack-overflow-large-test")]
const LARGE_TEST_WORDS: usize = 768;

/// `stack-overflow-large-test`: the address of the large frame's lowest
/// word, set before the fill (read by the probe after a fault: symbol
/// `kiseki_fw_stm32::status::LARGE_TEST_FRAME`). `#[used]`: nothing in
/// the firmware reads it, and its stores must stay.
#[cfg(feature = "stack-overflow-large-test")]
#[used]
static LARGE_TEST_FRAME: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// `stack-overflow-large-test`: how many words of the large frame the fill
/// has stored, counted after each store (`Release`: the word's store comes
/// first). After a fault the store that faulted is the word at index
/// `LARGE_TEST_WRITTEN` (address `LARGE_TEST_FRAME + 4 * WRITTEN`), or a
/// word or two later if the bus fault was imprecise (BFAR, when valid,
/// gives it exactly).
#[cfg(feature = "stack-overflow-large-test")]
#[used]
static LARGE_TEST_WRITTEN: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// `stack-overflow-large-test` feature (hwtest 363 step 6, K-618): with
/// interrupts off (no interrupt frame may cross first), recurse with small
/// frames, each written, until SP measured in this function is at most
/// 512 bytes above the start of the SRAM (`_stack_end`, 0x2000_0000 on the
/// F103: `build.rs` asserts the stack starts the RAM), then enter one frame
/// of 3 KiB whose bottom lies in the system memory (0x1FFF_F000..
/// 0x1FFF_F7FF), below the option bytes and the reserved 2032 bytes.
/// Where the large frame lies exactly (below the last level's frame, or in
/// its place if the compiler makes the call a tail call) is in
/// `LARGE_TEST_FRAME`, not derived from the SP measured here. In the image
/// built 2026-12-10 the call is a `bl`, each level takes 88 bytes, so the
/// last level's SP is in 0x2000_01AC..0x2000_0200 and the frame's lowest
/// word in 0x1FFF_F5A0..0x1FFF_F5F4. What the hardware test records:
/// whether a write of that frame faults and which (the two statics), or the
/// function returns (every write below the SRAM ignored). Returns the
/// frame's address and the words written.
#[cfg(feature = "stack-overflow-large-test")]
#[inline(never)]
fn stack_overflow_test_descend(depth: u32) -> (u32, u32) {
    const SRAM_START: u32 = 0x2000_0000;
    let sp = cortex_m::register::msp::read();
    if sp > SRAM_START + 512 {
        let pad = core::hint::black_box([depth; 8]);
        let (a, b) = stack_overflow_test_descend(depth.wrapping_add(1));
        // Used after the call (equal to `depth`, unknown to the compiler):
        // the recursion is not a tail call, every frame stays.
        return (a, b ^ pad[(depth % 8) as usize] ^ depth);
    }
    stack_overflow_test_large()
}

/// The 3 KiB frame of `stack-overflow-large-test`: uninitialised (no write
/// before the fill), its address stored in `LARGE_TEST_FRAME`, then filled
/// with that address from its lowest word up, `LARGE_TEST_WRITTEN` counted
/// after each word (checked in the image: the static's store, then an
/// ascending loop of a word store and the count's store). Exempt from
/// `fw/check-stack-frames.sh` by name: it exists only in that
/// hardware-test image.
#[cfg(feature = "stack-overflow-large-test")]
#[inline(never)]
fn stack_overflow_test_large() -> (u32, u32) {
    use core::mem::MaybeUninit;
    use core::sync::atomic::Ordering;
    let mut frame = [const { MaybeUninit::<u32>::uninit() }; LARGE_TEST_WORDS];
    // The frame escapes before the fill: its stores are not removed or
    // merged with the count's.
    let base = core::hint::black_box(&mut frame).as_ptr() as u32;
    LARGE_TEST_WRITTEN.store(0, Ordering::Release);
    LARGE_TEST_FRAME.store(base, Ordering::Release);
    let mut n: u32 = 0;
    for w in frame.iter_mut() {
        w.write(base);
        n = n.wrapping_add(1);
        LARGE_TEST_WRITTEN.store(n, Ordering::Release);
    }
    core::hint::black_box(&mut frame);
    (base, n)
}

#[cfg(all(feature = "stack-overflow-test", not(stack_below_statics)))]
compile_error!(
    "stack-overflow-test needs the stack below the statics (STM32F103 and STM32H7 images, K-618, K-665): \
     here it would write over them"
);
