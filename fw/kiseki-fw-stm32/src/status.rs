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
//! * Embassy's time driver (TIM3) dead -> this task never wakes -> reset.
//!
//! Timeout [`WATCHDOG_TIMEOUT_MS`] = 500 ms against a feed every
//! [`PERIOD_MS`] = 50 ms. Nothing legitimate blocks the executor for long:
//! critical sections (`motion::with_device`) last at most one motion tick
//! or one `Device::handle` (tens of microseconds); the driver bus UART,
//! USB enumeration and transfers are `await`s, not busy-waits. The reboot
//! into Katapult resets right away (inside one critical section). 500 ms
//! is short enough that a hang ends well before a heater could matter
//! (heaters are held off by this image anyway) and long enough to survive
//! LSI tolerance (nominal 32 kHz; embassy computes from 32 kHz).
//!
//! **Status LED patterns** (firmware-owned, never a host pin; user decision
//! 2026-11-26), 1 s frames in 50 ms steps:
//!
//! * no host: slow blink, 500 ms on / 500 ms off;
//! * host connected (USB port open and the host spoke within the host-loss
//!   timeout): heartbeat, two 100 ms flashes then 700 ms off;
//! * fault latched: fast blink, 100 ms on / 100 ms off (wins over the
//!   others);
//! * panic: steady on (panic handler), then the watchdog resets the chip;
//! * hang: frozen in whatever state, then the watchdog resets the chip;
//! * reboot into the bootloader: off.

use crate::{boot, motion};
use core::sync::atomic::{AtomicU32, Ordering};
use embassy_stm32::pac;
use embassy_stm32::pac::iwdg::vals::{Key, Pr};
use embassy_time::Timer;
use kiseki_proto::ResetCause;

/// Supervisor period.
pub const PERIOD_MS: u64 = 50;

/// IWDG timeout. PROPOSED (docs/decisions.md).
pub const WATCHDOG_TIMEOUT_MS: u32 = 500;

/// IWDG reload for [`WATCHDOG_TIMEOUT_MS`] at LSI 32 kHz / 4 (8 kHz):
/// 4000 counts = 500 ms (12-bit counter, at most 4095).
const RELOAD: u16 = (WATCHDOG_TIMEOUT_MS * 8 - 1) as u16;
const _: () = assert!(WATCHDOG_TIMEOUT_MS * 8 - 1 <= 0xFFF);

/// Start the IWDG (500 ms) with plain register writes (no peripheral
/// ownership needed, so it can run before `embassy_stm32::init`). Also
/// freezes it while a debug probe halts the core (DBGMCU), so breakpoints
/// do not reset the chip. Cannot be undone.
pub fn start_watchdog() {
    pac::RCC.apbenr1().modify(|w| w.set_dbgen(true));
    pac::DBGMCU.apb1fzr().modify(|w| w.set_iwdg(true));
    let iwdg = pac::IWDG;
    // Start first (this also forces the LSI on), then configure.
    iwdg.kr().write(|w| w.set_key(Key::START));
    iwdg.kr().write(|w| w.set_key(Key::ENABLE));
    iwdg.pr().write(|w| w.set_pr(Pr::DIVIDE_BY4));
    iwdg.rlr().write(|w| w.set_rl(RELOAD));
    // The new values take effect after a few LSI cycles; wait for that,
    // bounded (the reset values are /4 and 4095, i.e. 512 ms, so leaving
    // early is harmless).
    for _ in 0..100_000u32 {
        let sr = iwdg.sr().read();
        if !sr.pvu() && !sr.rvu() {
            break;
        }
    }
    feed();
}

/// Reload the IWDG counter.
pub fn feed() {
    pac::IWDG.kr().write(|w| w.set_key(Key::RESET));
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

/// Read and clear the reset flags (RCC_CSR; RMVF clears them, so the next
/// boot reports only its own cause).
pub fn take_reset_cause() -> ResetCause {
    let csr = pac::RCC.csr().read();
    let cause = ResetCause {
        power: csr.pwrrstf(),
        pin: csr.pinrstf(),
        software: csr.sftrstf(),
        independent_watchdog: csr.iwdgrstf(),
        window_watchdog: csr.wwdgrstf(),
        low_power: csr.lpwrrstf(),
        option_byte: csr.oblrstf(),
    };
    pac::RCC.csr().modify(|w| w.set_rmvf(true));
    cause
}

/// LED state at step `n` (0..20) of a 1 s frame.
fn pattern(n: u32, fault: bool, host: bool) -> bool {
    if fault {
        (n / 2).is_multiple_of(2)
    } else if host {
        matches!(n, 0 | 1 | 4 | 5)
    } else {
        n < 10
    }
}

/// The supervisor task: never returns. `watchdog`: the IWDG was started
/// ([`start_watchdog`]); feed it.
pub async fn run(watchdog: bool) -> ! {
    let mut seen = MOTION_TICKS.load(Ordering::Relaxed);
    // Layer 2: motion tick stalled (SysTick dead, fw-core wedged): the
    // heater PWM and every device check have stopped with the pins as they
    // were; force the safe levels from here, on every period.
    let mut motion =
        kiseki_fw_support::stall::StallWatch::new(seen, kiseki_fw_support::stall::MOTION_STALL_MS);
    let mut forced = false;
    let mut step: u32 = 0;
    let mut frames: u32 = 0;
    #[cfg(feature = "watchdog-test")]
    let mut test_ms: u64 = 0;
    loop {
        let now = MOTION_TICKS.load(Ordering::Relaxed);
        let b = SUPERVISOR_BEAT.load(Ordering::Relaxed);
        SUPERVISOR_BEAT.store(b.wrapping_add(1), Ordering::Relaxed);
        if motion.check(now, PERIOD_MS as u32) {
            crate::hal::force_safe_levels();
            if !forced {
                defmt::error!("motion tick stalled: heaters, fans and drivers forced off");
                forced = true;
            }
            // Latch `MotionStalled` (disarms every heater, raised once): if
            // the tick resumes, nothing heats until the host clears and
            // re-arms; fw-core re-asserts every output level itself.
            motion::with_device(|d| d.motion_stalled());
        } else {
            forced = false;
        }
        // Feed only if the motion interrupt ran since the last feed.
        if now != seen && watchdog {
            feed();
        }
        seen = now;

        let session = crate::link::session_open();
        let state = motion::with_device(|d| {
            let reboot = d.bootloader_pending();
            let fault = d.fault().is_some();
            let host = session && d.host_active();
            let on = !reboot && pattern(step, fault, host);
            d.hal_mut().set_status(on);
            let cost = if step == 0 {
                Some((
                    d.hal_mut().take_tick_cost_max(),
                    d.hal_mut().take_tick_stats(),
                ))
            } else {
                None
            };
            (reboot, cost)
        });
        if let Some((reboot, cost)) = state {
            if let Some((cost, (late, hold))) = cost {
                frames = frames.wrapping_add(1);
                if frames.is_multiple_of(10) {
                    let overruns = motion::with_device(|d| d.hal().overruns()).unwrap_or(0);
                    defmt::info!(
                        "motion tick max cost {} device ticks (period {}), max entry lateness {} device ticks, longest Device::handle {} device ticks, overrunning ticks while moving {}",
                        cost,
                        motion::MOTION_TICK_TICKS,
                        late,
                        hold,
                        overruns
                    );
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

        #[cfg(feature = "watchdog-test")]
        {
            test_ms = test_ms.saturating_add(PERIOD_MS);
            if test_ms >= 10_000 {
                defmt::warn!("watchdog-test: hanging the executor (SysTick keeps running)");
                watchdog_test_hang();
            }
        }

        step = (step + 1) % 20;
        Timer::after_millis(PERIOD_MS).await;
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
