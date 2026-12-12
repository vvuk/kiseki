// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Supervisor: hardware watchdog feed, status LED, reset cause.
//!
//! The watchdog (`board::WATCHDOG`, default on; embassy-rp's driver of the
//! RP2040 watchdog, datasheet section 4.7) is fed every [`PERIOD_MS`] by
//! this task only while the motion interrupt keeps ticking, so a stuck
//! executor or a stopped motion tick resets the chip within
//! [`WATCHDOG_TIMEOUT_MS`]. There is no power output to make safe on a
//! eddy-probe-only device; a reset ends the session and the host sees the
//! device vanish (its triggered stops then fault by keepalive on the
//! device that owns the motors, `docs/triggered-stops.md`).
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
//! UF2). The eddy-probe-only Eddy USB has no outputs; a future RP2040 board
//! with motors or heaters relies on the same fw-core refusal while a
//! stream runs and on fw-core's outputs-off step before the flag is set.

use crate::motion::MOTION_TICKS;
use core::sync::atomic::Ordering;
use embassy_rp::watchdog::{ResetReason, Watchdog};
use embassy_time::{Duration, Timer};
use kiseki_fw_support::status_led::{Blinker, Pattern, STEP_MS};
use kiseki_proto::ResetCause;

/// Supervisor period, one status LED step.
pub const PERIOD_MS: u64 = STEP_MS;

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

/// The supervisor loop (never returns).
pub async fn run(mut wd: Watchdog, watchdog: bool, mut led: Option<crate::Led>) -> ! {
    let timeout = Duration::from_millis(u64::from(WATCHDOG_TIMEOUT_MS));
    if watchdog {
        wd.pause_on_debug(true);
        wd.set_scratch(ARMED_SCRATCH, ARMED_MAGIC);
        wd.start(timeout);
    }
    let mut last = MOTION_TICKS.load(Ordering::Relaxed);
    let mut blinker = Blinker::default();
    loop {
        Timer::after_millis(PERIOD_MS).await;
        let ticks = MOTION_TICKS.load(Ordering::Relaxed);
        if watchdog && ticks != last {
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
            embassy_rp::rom_data::reset_to_usb_boot(0, 0);
        }
        if let Some(led) = led.as_mut() {
            let faulted = crate::motion::with_link(|l| l.ctx.fault().is_some()).unwrap_or(false);
            let pattern = if faulted {
                Pattern::Fault
            } else if crate::usb_link::session_open() {
                if crate::board::STATUS_LED_STEADY {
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
