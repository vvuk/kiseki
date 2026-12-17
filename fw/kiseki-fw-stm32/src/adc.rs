// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Thermistor ADC sampling.
//!
//! Shared source: `kiseki-fw-rp` includes this file by `#[path]` (an edit
//! here must build there too: `scripts/check-fw.sh eddy-usb`).
//!
//! A thread-mode task converts every board `thermistor` pin once per
//! millisecond (`chip::Thermistors`: ADC1 on the G0; ADC3 or ADC1 on the
//! H723, chosen from the pins; 12-bit results, the wire's scale) and
//! publishes each result with a sequence number in [`LATEST`]
//! (`kiseki_fw_support::adc_latest`, host-tested). The motion
//! interrupt (fw-core, `Thermal::adc_read`) takes the latest value of
//! each channel 64 times a second and sums 16 per report; a value it has
//! already taken (the task stalled) counts as missing, so a stuck ADC task
//! becomes `SensorStale` within two reports.
//!
//! The conversion is a short busy wait in the task, not in the interrupt:
//! the motion tick preempts it and is never delayed by it. The ADC
//! reference VREF+ is the 3.3 V rail on the supported boards, the same
//! rail that feeds the thermistor pull-ups, so the reading is ratiometric
//! and needs no VREFINT correction. The ADC is calibrated at start.

use crate::board;
use core::sync::atomic::{AtomicU32, Ordering};
use embassy_time::Timer;
use kiseki_fw_support::adc_latest as latest;

/// Per channel: `seq << 16 | value` of the latest conversion (`seq` 0 =
/// none yet). Plain loads and stores (no CAS on Cortex-M0+).
pub static LATEST: [AtomicU32; board::ADC_COUNT] = [const { AtomicU32::new(0) }; board::ADC_COUNT];

/// Conversion period.
pub const PERIOD_MS: u64 = 1;

/// The sampling task (never returns).
pub async fn run(mut adc: crate::chip::Thermistors) {
    let mut seq: u32 = 0;
    loop {
        seq = latest::next_seq(seq);
        for (i, slot) in LATEST.iter().enumerate() {
            // A failed conversion leaves the slot as it was: missing, not
            // the last value again (`kiseki_fw_support::adc_latest`).
            if let Some(v) = adc.read(i) {
                slot.store(latest::pack(seq, v), Ordering::Relaxed);
            }
        }
        Timer::after_millis(PERIOD_MS).await;
    }
}

/// The latest conversion of `ch` if it is newer than `seen` (updated).
pub fn take(ch: usize, seen: &mut u16) -> Option<u16> {
    latest::take(LATEST.get(ch)?.load(Ordering::Relaxed), seen)
}
