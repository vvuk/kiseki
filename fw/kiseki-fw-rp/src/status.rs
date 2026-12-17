// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Supervisor: hardware watchdog feed, status LED, reset cause.
//!
//! The watchdog (`board::WATCHDOG`, default on; embassy-rp's driver of the
//! RP2040 watchdog, datasheet section 4.7) is fed every [`PERIOD_MS`] by
//! this task (core 0) only while the motion interrupt (core 1) keeps
//! ticking and neither core has stopped on a panic or fault
//! (`kiseki_fw_support::dual_core::supervise`), so a stuck executor (core
//! 0), a stopped motion tick (core 1) or a stopped core resets the chip
//! within [`WATCHDOG_TIMEOUT_MS`] of the last feed. `__pre_init` stops the watchdog at boot
//! (ramimage.rs); `main` arms it ([`start_watchdog`]) before the motion
//! interrupt starts. A reset ends the session and the host sees the device
//! vanish (its triggered stops then fault by keepalive on the device that
//! owns the motors, `docs/triggered-stops.md`).
//!
//! LED (`kiseki_fw_support::status_led`, as on the STM32): fast blink,
//! 100 ms on / 100 ms off, with a fault latched; slow blink, 1 s on / 1 s
//! off, with a host session; 2 flashes then 1 s dark without one; off
//! while rebooting into the bootloader.
//!
//! Reboot into the ROM's USB bootloader: when fw-core has accepted
//! `kiseki/bootloader/enter` (`bootloader_pending`; fw-core first stops
//! every motion stream, releases the drivers and turns heaters off), this
//! task waits `BOOTLOADER_REBOOT_DELAY_MS` for the reply to leave, then
//! calls the ROM's `reset_to_usb_boot` (RP2040 datasheet 2.8.3.1.5): the
//! chip resets through the watchdog into BOOTSEL mode (USB mass storage,
//! UF2). fw-core refuses the request while a stream runs and turns the
//! heaters off before it sets the flag; PWM outputs (fans) keep their
//! duty until the terminal force (`safe::force_terminal`), which drives
//! every safe pin to its level and holds it up to the reset: the request
//! plus one period of this task (`PERIOD_MS`) plus the delay.
//!
//! Stall layer 2 (`kiseki_fw_support::stall`, as on the STM32): when the
//! motion interrupt stops ticking, or core 1 left a stop note
//! (`panic::STOP`), this task forces the safe levels
//! (`safe::force_recoverable`) every period and latches `MotionStalled`;
//! the motion interrupt in turn watches [`SUPERVISOR_BEAT`]. This task
//! also logs what the motion tick may not (it logs nothing itself): the
//! overrun guard's trip and core 1's stop note.

use crate::motion::MOTION_TICKS;
use core::sync::atomic::{AtomicU32, Ordering};
use embassy_rp::watchdog::{ResetReason, Watchdog};
use embassy_time::{Duration, Timer};
use kiseki_fw_support::dual_core::supervise;
use kiseki_fw_support::stall::StallWatch;
use kiseki_fw_support::status_led::{Blinker, Pattern, STEP_MS};
use kiseki_proto::ResetCause;

/// Supervisor period, one status LED step.
pub const PERIOD_MS: u64 = STEP_MS;

/// Periods between two looks at the motion tick's flash reads (1 s).
const XIP_LOG_PERIODS: u32 = (1000 / PERIOD_MS) as u32;

/// Watchdog timeout (the STM32 IWDG's). PROPOSED.
pub const WATCHDOG_TIMEOUT_MS: u32 = 500;

/// Written to watchdog scratch register [`ARMED_SCRATCH`] while this
/// firmware's own watchdog is armed, and cleared before a reboot it asks
/// for: the mark that tells a watchdog timeout of this firmware from a
/// reboot the ROM made through the watchdog timer.
const ARMED_MAGIC: u32 = 0x4b53_4b57; // "KSKW"
/// Scratch 0: the ROM uses 4..7 for its watchdog boot (datasheet 2.8.1.1),
/// nothing here uses 0..3. Scratch registers keep their value through a
/// watchdog reset (datasheet 4.7.4).
const ARMED_SCRATCH: usize = 0;

/// The reset cause of this boot. Call before [`run`] arms the watchdog.
///
/// The watchdog's REASON register says whether the watchdog reset the
/// chip. Its timer bit alone does not mean this firmware hung: the ROM
/// reboots through the same timer, both for `reset_to_usb_boot` and for
/// PICOBOOT's REBOOT that starts the image after a flash (seen on the
/// Eddy USB: every flash was reported as a watchdog timeout, ksk-a3rq).
/// So: timer with [`ARMED_MAGIC`] still in scratch -> `independent_watchdog`
/// (our watchdog was armed and nobody cleared the mark: a timeout); timer
/// without it -> `software` (a reboot somebody asked for); forced ->
/// `software`. Otherwise the chip-level CHIP_RESET register (datasheet
/// 2.10.7, VREG_AND_CHIP_RESET): HAD_POR -> `power` (power-on or
/// brown-out), HAD_RUN (the RUN pin) and HAD_PSM_RESTART (the debug port)
/// -> `pin`. None of them set reports nothing.
pub fn reset_cause(wd: &Watchdog) -> ResetCause {
    let mut c = ResetCause::default();
    match wd.reset_reason() {
        Some(ResetReason::TimedOut) => {
            if embassy_rp::pac::WATCHDOG.scratch0().read() == ARMED_MAGIC {
                c.independent_watchdog = true;
            } else {
                c.software = true;
            }
        }
        Some(ResetReason::Forced) => c.software = true,
        None => {
            let r = embassy_rp::pac::VREG_AND_CHIP_RESET.chip_reset().read();
            c.power = r.had_por();
            c.pin = r.had_run() || r.had_psm_restart();
        }
    }
    c
}

/// The supervisor's beat: advanced every period; the motion interrupt
/// latches `SupervisorLost` when it stops (`motion.rs`).
pub static SUPERVISOR_BEAT: AtomicU32 = AtomicU32::new(0);

/// PSM WDSEL bit of RESETS (RP2040 datasheet 2.13.5, Table 200, printed
/// p. 168): with it set, a watchdog reset also resets the reset controller,
/// which puts IO_BANK0 and PADS_BANK0 back in reset (every pad to its reset
/// state) and, by the power-on order, every block after it (DS 2.13.4).
pub const WDSEL_RESETS: u32 = 1 << 3;

/// Arm the watchdog (`board::WATCHDOG`; before the motion interrupt
/// starts) and read PSM WDSEL back: `Ok(wdsel)`, or `Err(wdsel)` when a
/// watchdog reset would not reset the pads (RESETS not selected; embassy-rp
/// 0.10.0's `Watchdog::start` selects every block but ROSC and XOSC): the
/// caller latches a boot lock-out.
///
/// Only bit 3 (RESETS) passes. Bits 0-2 (ROSC, XOSC, CLOCKS) would restart
/// RESETS too, since a PSM restart resets every block after it in the
/// power-on order (DS 2.13.4, printed p. 166), but the check stays on the
/// one block whose reset puts the pads in reset: stricter, it cannot pass
/// a scope that misses them, and embassy-rp's value has bit 3.
pub fn start_watchdog(wd: &mut Watchdog) -> Result<u32, u32> {
    wd.pause_on_debug(true);
    wd.set_scratch(ARMED_SCRATCH, ARMED_MAGIC);
    wd.start(Duration::from_millis(u64::from(WATCHDOG_TIMEOUT_MS)));
    let wdsel = embassy_rp::pac::PSM.wdsel().read().0;
    if wdsel & WDSEL_RESETS == 0 {
        Err(wdsel)
    } else {
        Ok(wdsel)
    }
}

/// The supervisor loop (never returns). `watchdog`: [`start_watchdog`] ran.
pub async fn run(mut wd: Watchdog, watchdog: bool, mut led: Option<crate::Led>) -> ! {
    let timeout = Duration::from_millis(u64::from(WATCHDOG_TIMEOUT_MS));
    let mut last = MOTION_TICKS.load(Ordering::Relaxed);
    // Layer 2: motion tick stalled (SysTick dead, fw-core wedged): force
    // the safe levels from here, every period, and latch `MotionStalled`.
    let mut motion = StallWatch::new(last, kiseki_fw_support::stall::MOTION_STALL_MS);
    let mut forced = false;
    let mut blinker = Blinker::default();
    // Motion ticks that read flash (`motion::XIP_TICKS`), as last logged,
    // and the periods until the next look (at most one line a second).
    let mut xip_logged = 0u32;
    let mut xip_wait = 0u32;
    // The overrun guard's trip and core 1's stop note, logged once each.
    let mut trip_logged = false;
    let mut stop_logged = false;
    loop {
        Timer::after_millis(PERIOD_MS).await;
        xip_wait = xip_wait.saturating_sub(1);
        if xip_wait == 0 {
            xip_wait = XIP_LOG_PERIODS;
            let n = crate::motion::XIP_TICKS.load(Ordering::Relaxed);
            if n != xip_logged {
                xip_logged = n;
                defmt::error!(
                    "motion tick read flash (XIP) in {=u32} ticks so far, at most {=u32} accesses in one: code or data outside the SRAM image",
                    n,
                    crate::motion::XIP_MAX.load(Ordering::Relaxed)
                );
            }
        }
        let b = SUPERVISOR_BEAT.load(Ordering::Relaxed);
        SUPERVISOR_BEAT.store(b.wrapping_add(1), Ordering::Relaxed);
        let ticks = MOTION_TICKS.load(Ordering::Relaxed);
        let stalled = motion.check(ticks, PERIOD_MS as u32);
        let stopped = crate::panic::STOP.get();
        let act = supervise(watchdog, ticks != last, stalled, stopped.is_some());
        if let Some(st) = stopped
            && !stop_logged
        {
            stop_logged = true;
            defmt::error!(
                "core {=u8} stopped ({}, detail {=u32:#010x}): pins forced safe, watchdog no longer fed",
                st.core,
                st.kind,
                st.detail
            );
        }
        if crate::motion::tick_tripped() && !trip_logged {
            trip_logged = true;
            defmt::error!(
                "motion tick over budget: TickOverrun, motion interrupt reduced to intake until reset"
            );
        }
        if act.force {
            crate::safe::force_recoverable();
            if !forced {
                defmt::error!("motion tick stalled: drivers, heaters and fans forced off");
                forced = true;
            }
            let _ = crate::motion::with_link(|l| l.ctx.motion_stalled(&mut l.hal));
        } else {
            forced = false;
        }
        if act.feed {
            wd.feed(timeout);
        }
        last = ticks;
        if crate::motion::with_link(|l| l.ctx.bootloader_pending()).unwrap_or(false) {
            // Accepted by fw-core (outputs already off): let the reply
            // leave, then the ROM resets into BOOTSEL. Bounded: the delay
            // (well under the watchdog timeout), then no return.
            if let Some(led) = led.as_mut() {
                led.set(false);
            }
            Timer::after_millis(u64::from(kiseki_fw_core::BOOTLOADER_REBOOT_DELAY_MS)).await;
            if watchdog {
                wd.feed(timeout);
            }
            // A reboot that was asked for, not a timeout (`reset_cause`).
            wd.set_scratch(ARMED_SCRATCH, 0);
            // Every safe pin to its level by the pad overrides, with
            // nothing able to run in between: the heaters again (fw-core
            // turned them off before setting the flag), the fans here.
            cortex_m::interrupt::disable();
            crate::safe::force_terminal();
            // Core 1 held in reset: nothing runs beside the ROM's reboot.
            crate::core1::stop();
            embassy_rp::rom_data::reset_to_usb_boot(0, 0);
        }
        if let Some(led) = led.as_mut() {
            let faulted = crate::motion::with_link(|l| l.ctx.fault().is_some()).unwrap_or(false);
            let pattern = if faulted {
                Pattern::Fault
            } else if crate::usb_link::session_open() {
                if cfg!(feature = "bench-stream") {
                    Pattern::Bench
                } else if crate::board::STATUS_LED_STEADY {
                    Pattern::Steady
                } else {
                    Pattern::Normal
                }
            } else {
                Pattern::NO_HOST
            };
            led.set(blinker.next(pattern));
        }
    }
}
