// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The build's I2C bus as the shared LDC1612 task's [`BusPort`]
//! (`KISEKI_EDDY_PROBE`, `board::EDDY_PROBE_BUS`; the task and its tests are
//! `kiseki_fw_support::ldc1612_task`, the bus logic `kiseki_fw_support::i2c`).
//!
//! [`Port::open`] builds the embassy-stm32 async driver (DMA +
//! interrupts) at the clock and pull-ups the task asks for (the printer
//! config's bus mode from `kiseki/eddy-probe/cfg`, applied at run time;
//! 400 kHz without internal pull-ups before any configuration, user
//! decision 2026-12-02). Embassy's `Config::timeout` (the
//! task's per-transfer bound, `i2c::transaction_timeout_us`) bounds its own
//! busy waits on BUSY/START inside a transfer; the task bounds every
//! transfer future with the same value. Building the driver resets the
//! peripheral (`rcc.enable_and_reset`), dropping it gates its clock, and
//! a transfer future dropped mid-flight disables its DMA requests and
//! interrupts (embassy-stm32 0.6.0 `i2c/v2.rs`, `OnDrop`).
//! [`Port::lines`] gives the pins as open-drain GPIOs with the internal
//! pull-ups on exactly when the mode has them; the task holds them through
//! the retry pause (dropping the driver puts the pins in analog mode,
//! pull-ups off, so without this the lines would float for the whole pause
//! on a bus with internal pull-ups only) and clocks the bus free with them.

use crate::board;
use embassy_stm32::Peri;
use embassy_stm32::gpio::{Flex, Pull, Speed};
use embassy_stm32::i2c::{self, I2c};
use embassy_stm32::mode::Async;
use embassy_stm32::peripherals::{DMA1_CH1, DMA1_CH2};
use embassy_stm32::time::Hertz;
use embassy_time::Duration;
use kiseki_fw_support::i2c as bus;
use kiseki_fw_support::ldc1612_task::{BusPort, OdLines};
use kiseki_proto::EddyProbeBusMode;

/// (I2C, SCL, SDA, TX DMA, RX DMA), from `board::eddy_probe_parts!`.
pub struct Port {
    pub i2c: Peri<'static, board::EddyProbeI2c>,
    pub scl: Peri<'static, board::EddyProbeScl>,
    pub sda: Peri<'static, board::EddyProbeSda>,
    pub tx: Peri<'static, DMA1_CH1>,
    pub rx: Peri<'static, DMA1_CH2>,
}

impl BusPort for Port {
    type Bus<'a> = I2c<'a, Async, i2c::Master>;
    type Lines<'a> = OdLines<Flex<'a>>;

    /// Open drain, released, with the weak internal pull-up only when the
    /// mode in force has it (a bus with external pull-ups keeps the pins
    /// exactly as the driver had them).
    fn lines(&mut self, internal_pull_ups: bool) -> Self::Lines<'_> {
        let mut l = OdLines {
            scl: Flex::new(self.scl.reborrow()),
            sda: Flex::new(self.sda.reborrow()),
        };
        l.scl.set_high();
        l.sda.set_high();
        let pull = if internal_pull_ups {
            Pull::Up
        } else {
            Pull::None
        };
        l.scl.set_as_input_output_pull(Speed::Low, pull);
        l.sda.set_as_input_output_pull(Speed::Low, pull);
        l
    }

    /// `mode`'s clock; the MCU's internal pull-ups on SCL and SDA when
    /// the mode asks for them (about 40 kOhm, DS13560 Rev 6 p. 93: only
    /// for a slow bus whose boards have none, `docs/eddy-probe.md`
    /// "Firmware").
    fn open(&mut self, mode: EddyProbeBusMode) -> Self::Bus<'_> {
        let mut c = i2c::Config::default();
        c.frequency = Hertz(u32::from(mode.khz) * 1_000);
        c.timeout = Duration::from_micros(u64::from(bus::transaction_timeout_us(mode.khz)));
        c.scl_pullup = mode.internal_pull_ups;
        c.sda_pullup = mode.internal_pull_ups;
        I2c::new(
            self.i2c.reborrow(),
            self.scl.reborrow(),
            self.sda.reborrow(),
            self.tx.reborrow(),
            self.rx.reborrow(),
            board::EddyProbeIrqs,
            c,
        )
    }
}
