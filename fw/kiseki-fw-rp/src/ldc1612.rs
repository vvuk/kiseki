// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! LDC1612 eddy probe driver on the RP2040's I2C (`docs/eddy-probe.md`,
//! `docs/rp2040.md`): the shared sampling task
//! (`kiseki_fw_support::ldc1612_task`, host-tested, the same code as the
//! STM32 image's) over embassy-rp's async I2C driver.
//!
//! The seams here: [`Port`] builds the driver for a session at the
//! build's clock and pull-ups and clears the bus with the pins as GPIO;
//! [`Link`] is the hand-off to fw-core (`motion::with_link`), each
//! reading stamped with the device tick read before the lock.
//!
//! Cancellation (embassy-rp 0.10.0 `src/i2c.rs`): a transfer future
//! dropped by the task's timeout leaves the block mid-transaction (the
//! driver has no drop guard); the task then drops the driver, the bus
//! clear takes the pins back as GPIO (the block no longer drives them)
//! and the next `I2c::new_async` resets the block (`reset::reset` in
//! `new_inner`) before configuring it, so nothing of the cancelled
//! transfer survives into the next session.

use crate::board;
use crate::hal::TickTimer;
use crate::motion;
use crate::outbox::ChannelOutbox;
use defmt::info;
use embassy_rp::Peri;
use embassy_rp::gpio::{Level, OutputOpenDrain};
use embassy_rp::i2c::{self, I2c, Instance, SclPin, SdaPin};
use embassy_rp::interrupt::typelevel::Binding;
use kiseki_fw_support::i2c::{self as bus_logic, OpenDrainPair};
use kiseki_fw_support::ldc1612_task::{self as task, BusPort, EddyProbeLink, OdLines, PollTime};
use kiseki_proto::{EddyProbeConfig, EddyProbeConfigResult, EddyProbeReading};

/// EddyProbe index this task samples.
const EDDY_PROBE: u8 = 0;

/// The I2C block, its pins and interrupt binding.
pub struct Port<T: Instance + 'static, C: SclPin<T> + 'static, D: SdaPin<T> + 'static, B> {
    pub i2c: Peri<'static, T>,
    pub scl: Peri<'static, C>,
    pub sda: Peri<'static, D>,
    pub irqs: B,
}

impl<T, C, D, B> BusPort for Port<T, C, D, B>
where
    T: Instance + 'static,
    C: SclPin<T> + 'static,
    D: SdaPin<T> + 'static,
    B: Binding<T::Interrupt, i2c::InterruptHandler<T>> + Copy,
{
    type Bus<'a>
        = I2c<'a, T, i2c::Async>
    where
        Self: 'a;
    type Lines<'a>
        = OdLines<OutputOpenDrain<'a>>
    where
        Self: 'a;

    /// The two pins as open-drain GPIOs, released, with this build's
    /// pull-ups (the I2C block not attached); the task holds them through
    /// the retry pause, so with internal pull-ups the lines stay pulled up
    /// instead of taking the pad reset state (pull-down) for the pause.
    fn lines(&mut self) -> Self::Lines<'_> {
        let mut l = OdLines {
            scl: OutputOpenDrain::new(self.scl.reborrow(), Level::High),
            sda: OutputOpenDrain::new(self.sda.reborrow(), Level::High),
        };
        l.scl
            .set_pullup(board::EDDY_PROBE_BUILT.mode.internal_pull_ups);
        l.sda
            .set_pullup(board::EDDY_PROBE_BUILT.mode.internal_pull_ups);
        l
    }

    fn open(&mut self) -> Self::Bus<'_> {
        let mut cfg = i2c::Config::default();
        cfg.frequency = u32::from(board::EDDY_PROBE_BUILT.mode.khz) * 1_000;
        // KISEKI_EDDY_PROBE_PULLUPS (default internal on this crate: the Eddy
        // USB's external pull-ups are unconfirmed, test #217).
        cfg.sda_pullup = board::EDDY_PROBE_BUILT.mode.internal_pull_ups;
        cfg.scl_pullup = board::EDDY_PROBE_BUILT.mode.internal_pull_ups;
        I2c::new_async(
            self.i2c.reborrow(),
            self.scl.reborrow(),
            self.sda.reborrow(),
            self.irqs,
            cfg,
        )
    }
}

struct Link;

impl EddyProbeLink for Link {
    fn take_job(&mut self) -> Option<EddyProbeConfig> {
        motion::with_link(|l| l.ctx.take_eddy_probe_job())
            .flatten()
            .map(|j| j.cfg)
    }

    fn config(&mut self) -> Option<EddyProbeConfig> {
        motion::with_link(|l| l.ctx.eddy_probe_config(EDDY_PROBE)).flatten()
    }

    fn push(&mut self, reading: EddyProbeReading, poll: Option<PollTime>) {
        let tick = TickTimer::now_raw();
        motion::with_link(|l| {
            l.ctx.eddy_probe_sample(EDDY_PROBE, tick, reading);
            if let Some(t) = poll {
                l.ctx
                    .eddy_probe_poll_time(EDDY_PROBE, t.dur_us, t.interval_us);
            }
        });
    }

    async fn finish(&mut self, r: EddyProbeConfigResult) {
        let _ = crate::outbox::wait_room(&motion::TX).await;
        motion::with_link(|l| {
            let mut out = ChannelOutbox::new(&motion::TX);
            l.ctx.finish_eddy_probe_job(r, &mut out);
        });
    }
}

/// The sampling task (never returns).
pub async fn run<T, C, D, B>(mut port: Port<T, C, D, B>) -> !
where
    T: Instance + 'static,
    C: SclPin<T> + 'static,
    D: SdaPin<T> + 'static,
    B: Binding<T::Interrupt, i2c::InterruptHandler<T>> + Copy,
{
    let (name, scl_name, sda_name) = board::EDDY_PROBE_BUS;
    info!("ldc1612 bus {} (SCL {}, SDA {})", name, scl_name, sda_name);
    {
        // The idle line levels with this build's pull-ups, before any
        // traffic (hardware test #217: high with internal pull-ups off
        // means the board has external ones).
        let mut l = port.lines();
        bus_logic::wait_us(&mut l, bus_logic::HALF_BIT_US);
        info!(
            "ldc1612 bus idle levels: SCL high {}, SDA high {} (internal pull-ups {})",
            l.scl_high(),
            l.sda_high(),
            board::EDDY_PROBE_BUILT.mode.internal_pull_ups
        );
    }
    task::run(&mut port, &mut Link, &board::EDDY_PROBE_BUILT).await
}
