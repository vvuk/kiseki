// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Reboot into the Katapult bootloader (blt-0fv4).
//!
//! Katapult stays in the bootloader after a reset when the last 8 bytes of
//! RAM hold its request value (`docs/katapult-interface.md`). The request is
//! written to [`KATAPULT_REQUEST_SLOT`], a plain static that the generated
//! `memory.x` places in exactly those bytes (by symbol name, checked by
//! linker ASSERTs; RAM and the stack end below it), followed by a system
//! reset, which keeps RAM. No `unsafe` is involved.

use crate::{board, motion};
use core::sync::atomic::{AtomicU32, Ordering};
use kiseki_fw_support::boot::katapult_request_words;

/// The Katapult request slot: low word first. Only placed at the top of RAM
/// in a Katapult build; elsewhere it is an unused ordinary static. The name
/// is matched by `memory.x` (`*KATAPULT_REQUEST_SLOT*`): keep it.
#[used]
static KATAPULT_REQUEST_SLOT: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];

/// The host asked for the bootloader (1200-baud touch, or
/// `kiseki/bootloader/enter` after its reply had time to leave, from
/// `status.rs`). In a Katapult build:
/// outputs to their safe state, then request the bootloader and reset; does
/// not return. Otherwise: ignored (logged), the device keeps running.
pub fn reboot_to_bootloader() {
    if !board::KATAPULT {
        defmt::warn!(
            "bootloader request ignored: bootloader {} cannot be entered from the application",
            board::BOOTLOADER
        );
        return;
    }
    defmt::info!("rebooting into Katapult");
    // One critical section: the motion interrupt cannot step or re-enable a
    // driver between the safe state and the reset. The control request that
    // carried DTR has already been accepted by the time this task runs; the
    // host is closing the port and ignores the rest.
    cortex_m::interrupt::free(|cs| {
        motion::all_off_masked(cs);
        crate::hal::force_safe_terminal();
        crate::hal::force_status_led_off();
        let [lo, hi] = katapult_request_words();
        let [slot_lo, slot_hi] = &KATAPULT_REQUEST_SLOT;
        slot_lo.store(lo, Ordering::SeqCst);
        slot_hi.store(hi, Ordering::SeqCst);
        cortex_m::peripheral::SCB::sys_reset()
    })
}
