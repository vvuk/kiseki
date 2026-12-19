// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! HX711 load-cell reader task (`docs/load-cell.md` "Firmware"), in images
//! built with the `load-cell` option. Thread mode; the decisions are
//! `kiseki_fw_support::hx711::Reader`'s, this file only drives the two
//! pins and hands readings to fw-core.
//!
//! One clock pulse ([`Pins::pulse`]): PD_SCK high, a busy wait of
//! [`HIGH_NS`], DOUT sampled, PD_SCK low, all with interrupts masked
//! (`cortex_m::interrupt::free`), so nothing can stretch the high phase
//! towards the chip's 50 µs maximum (T3) or the 60 µs power-down (HX711
//! datasheet 2009-06, p. 5); then [`LOW_NS`] low with interrupts on. The
//! motion interrupt waits at most one high phase per pulse, 25 to 27 times
//! per reading. The busy waits ask for 1 µs of core cycles, but
//! `cortex_m::asm::delay` runs a loop iteration per asked cycle, 3 to 5
//! cycles each on the F103 with its flash wait states: a high phase is
//! about 3 to 5 µs, the low phase as long, a reading about 0.2 to 0.3 ms.
//! That is well under T3's 50 µs, so the waits are not shortened.

use crate::board;
use crate::hal::TickTimer;
use crate::motion;
use crate::sites::Site;
use defmt::info;
use embassy_stm32::Peri;
use embassy_stm32::gpio::{Input, Level, Output, Pin, Pull, Speed};
use embassy_time::{Instant, Timer};
use kiseki_fw_support::hx711::{Hx711Bus, Reader, ReaderConfig};

/// The image's one load cell (index 0).
const LOAD_CELL: u8 = 0;

/// PD_SCK high time asked of the busy wait, ns (T3: 0.2 µs min, 1 µs
/// typical, 50 µs max); the wait takes about three to five times this.
const HIGH_NS: u32 = 1_000;
/// PD_SCK low time asked between pulses, ns (T4: 0.2 µs min).
const LOW_NS: u32 = 1_000;

/// Core clock cycles of at least `ns`.
const fn cycles(ns: u32) -> u32 {
    let c = (ns as u64 * crate::chip::SYSCLK_HZ as u64).div_ceil(1_000_000_000);
    if c == 0 { 1 } else { c as u32 }
}

/// The chip's two lines.
pub struct Pins {
    sck: Output<'static>,
    dout: Input<'static>,
}

impl Pins {
    /// PD_SCK an output, low (the chip runs); DOUT an input with the
    /// board's pull.
    pub fn new(sck: Peri<'static, impl Pin>, dout: Peri<'static, impl Pin>, pull: Pull) -> Self {
        Self {
            sck: Output::new(sck, Level::Low, Speed::Low),
            dout: Input::new(dout, pull),
        }
    }
}

impl Hx711Bus for Pins {
    fn dout_high(&mut self) -> bool {
        self.dout.is_high()
    }

    fn set_sck(&mut self, high: bool) {
        if high {
            self.sck.set_high();
        } else {
            self.sck.set_low();
        }
    }

    fn pulse(&mut self) -> bool {
        let bit = cortex_m::interrupt::free(|_| {
            self.sck.set_high();
            cortex_m::asm::delay(cycles(HIGH_NS));
            let bit = self.dout.is_high();
            self.sck.set_low();
            bit
        });
        cortex_m::asm::delay(cycles(LOW_NS));
        bit
    }
}

/// The reader task: never returns.
pub async fn run(mut pins: Pins) -> ! {
    let (name, sck, dout) = board::LOAD_CELL;
    info!("load cell {} (PD_SCK {}, DOUT {})", name, sck, dout);
    let mut reader = Reader::new();
    loop {
        let cfg = motion::with_link_at(Site::Other, |l| l.ctx.load_cell_config(LOAD_CELL))
            .flatten()
            .map(|(c, generation)| ReaderConfig {
                pulses: c.gain.pulses(),
                ready_timeout_us: c.ready_timeout_us,
                generation,
            });
        // The read tick: data-ready was seen at this poll.
        let tick = TickTimer::now_raw();
        let now_us = Instant::now().as_micros() as u32;
        let step = reader.step(now_us, cfg, &mut pins);
        if let Some((generation, reading)) = step.reading {
            motion::with_link_at(Site::Other, |l| {
                l.ctx.load_cell_sample(LOAD_CELL, generation, tick, reading);
            });
        }
        Timer::after_micros(u64::from(step.wait_us)).await;
    }
}
