// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The build's I2C bus as the shared LDC1612 task's [`BusPort`]
//! (`i2c-bus`, `board::EDDY_PROBE_BUS`; the task and its tests are
//! `kiseki_fw_support::ldc1612_task`, the bus logic `kiseki_fw_support::i2c`).
//!
//! [`Port::open`] builds the embassy-stm32 async driver (DMA +
//! interrupts) at the clock and pull-ups the task asks for (the printer
//! config's bus mode from `kiseki/eddy-probe/cfg`, applied at run time;
//! 400 kHz without internal pull-ups before any configuration, user
//! decision 2026-12-02). Embassy's `Config::timeout` (the
//! task's per-transfer bound, `i2c::transaction_timeout_us`) bounds the v2
//! driver's own busy waits on BUSY/START inside a transfer; the task bounds
//! every transfer future with the same value. Building the driver resets the
//! peripheral (`rcc.enable_and_reset`), dropping it gates its clock, and
//! a transfer future dropped mid-flight disables its DMA requests and
//! interrupts (embassy-stm32 0.6.0 `i2c/v2.rs`, `OnDrop`).
//! [`Port::lines`] gives the pins as open-drain GPIOs with the internal
//! pull-ups on exactly when the mode has them; the task holds them through
//! the retry pause (dropping the driver puts the pins in analog mode,
//! pull-ups off, so without this the lines would float for the whole pause
//! on a bus with internal pull-ups only) and clocks the bus free with them.
//!
//! STM32F103 (I2C2, the Sovol Zero toolhead's; embassy-stm32 0.6.0
//! `i2c/v1.rs`, the same `OnDrop` on a dropped transfer): its async
//! transfers wait only on interrupts, with no deadline (`Config::timeout`
//! is used by v1's blocking and slave paths only), so the task's
//! `with_timeout` is the one bound there. The F1's GPIO has no pull-up on a pin in
//! open-drain output or alternate-function mode (RM0008 Rev 21, Table 20,
//! p. 161), so the internal pull-ups are never on there (the config
//! loader refuses `internal-pull-ups` on an F103 bus). Its DMA channels,
//! DMA1 4 and 5, are the accelerometer's SPI2's too when the image has
//! both (`shared_sensor_dma`, K-553): the port then takes them from the
//! image's `DmaShare` before a session ([`BusPort::claim`]) and gives
//! them back when fw-core lets the eddy probe hold nothing
//! ([`BusPort::release`]).

use crate::board;
use embassy_stm32::Peri;
#[cfg(not(chip_family = "f1"))]
use embassy_stm32::gpio::Pull;
use embassy_stm32::gpio::{Flex, Speed};
use embassy_stm32::i2c::{self, I2c};
use embassy_stm32::mode::Async;
use embassy_stm32::time::Hertz;
use embassy_time::Duration;
use kiseki_fw_support::i2c as bus;
use kiseki_fw_support::ldc1612_task::{BusPort, OdLines};
use kiseki_proto::EddyProbeBusMode;

/// (I2C, SCL, SDA, TX DMA, RX DMA), from `board::eddy_probe_parts!`.
#[cfg(not(shared_sensor_dma))]
pub struct Port {
    pub i2c: Peri<'static, board::EddyProbeI2c>,
    pub scl: Peri<'static, board::EddyProbeScl>,
    pub sda: Peri<'static, board::EddyProbeSda>,
    pub tx: Peri<'static, board::EddyProbeTxDma>,
    pub rx: Peri<'static, board::EddyProbeRxDma>,
}

/// (I2C, SCL, SDA) and the claim on the DMA channels shared with the
/// accelerometer, from `board::eddy_probe_parts!`.
#[cfg(shared_sensor_dma)]
pub struct Port<'s> {
    pub i2c: Peri<'static, board::EddyProbeI2c>,
    pub scl: Peri<'static, board::EddyProbeScl>,
    pub sda: Peri<'static, board::EddyProbeSda>,
    pub dma: kiseki_fw_support::sensor_dma::Claim<'s, board::SensorDma>,
}

/// Open drain on a pin, released; the internal pull-up as asked where
/// the GPIO has one in this mode (not on the F1).
fn od(pin: &mut Flex<'_>, _internal_pull_up: bool) {
    pin.set_high();
    #[cfg(not(chip_family = "f1"))]
    pin.set_as_input_output_pull(
        Speed::Low,
        if _internal_pull_up {
            Pull::Up
        } else {
            Pull::None
        },
    );
    #[cfg(chip_family = "f1")]
    pin.set_as_input_output(Speed::Low);
}

#[cfg(not(shared_sensor_dma))]
impl BusPort for Port {
    type Bus<'a> = I2c<'a, Async, i2c::Master>;
    type Lines<'a> = OdLines<Flex<'a>>;
    fn lines(&mut self, internal_pull_ups: bool) -> Self::Lines<'_> {
        lines(&mut self.scl, &mut self.sda, internal_pull_ups)
    }
    fn open(&mut self, mode: EddyProbeBusMode) -> Option<Self::Bus<'_>> {
        open(self, mode)
    }
}

#[cfg(shared_sensor_dma)]
impl<'s> BusPort for Port<'s> {
    type Bus<'a>
        = I2c<'a, Async, i2c::Master>
    where
        Self: 'a;
    type Lines<'a>
        = OdLines<Flex<'a>>
    where
        Self: 'a;
    fn lines(&mut self, internal_pull_ups: bool) -> Self::Lines<'_> {
        lines(&mut self.scl, &mut self.sda, internal_pull_ups)
    }
    fn open(&mut self, mode: EddyProbeBusMode) -> Option<Self::Bus<'_>> {
        open(self, mode)
    }
    fn claim(&mut self) -> bool {
        match self.dma.get() {
            Ok(_) => true,
            Err(_holder) => false,
        }
    }
    fn release(&mut self) {
        self.dma.release();
    }
}

/// The pins as released open-drain GPIOs (see [`BusPort::lines`]).
fn lines<'a>(
    scl: &'a mut Peri<'static, board::EddyProbeScl>,
    sda: &'a mut Peri<'static, board::EddyProbeSda>,
    internal_pull_ups: bool,
) -> OdLines<Flex<'a>> {
    let mut l = OdLines {
        scl: Flex::new(scl.reborrow()),
        sda: Flex::new(sda.reborrow()),
    };
    od(&mut l.scl, internal_pull_ups);
    od(&mut l.sda, internal_pull_ups);
    l
}

/// The driver at `mode` (see [`BusPort::open`]); `None` while the shared
/// DMA channels are not held.
#[cfg(not(shared_sensor_dma))]
fn open(p: &mut Port, mode: EddyProbeBusMode) -> Option<I2c<'_, Async, i2c::Master>> {
    let c = config(mode);
    let Port {
        i2c,
        scl,
        sda,
        tx,
        rx,
    } = p;
    Some(I2c::new(
        i2c.reborrow(),
        scl.reborrow(),
        sda.reborrow(),
        tx.reborrow(),
        rx.reborrow(),
        board::EddyProbeIrqs,
        c,
    ))
}

#[cfg(shared_sensor_dma)]
fn open<'a>(p: &'a mut Port<'_>, mode: EddyProbeBusMode) -> Option<I2c<'a, Async, i2c::Master>> {
    let c = config(mode);
    let Port { i2c, scl, sda, dma } = p;
    let (tx, rx) = dma.get().ok()?;
    Some(I2c::new(
        i2c.reborrow(),
        scl.reborrow(),
        sda.reborrow(),
        tx.reborrow(),
        rx.reborrow(),
        board::EddyProbeIrqs,
        c,
    ))
}

/// `mode`'s clock and transfer bound; the MCU's internal pull-ups on SCL
/// and SDA when the mode asks for them and the GPIO has them (about
/// 40 kOhm on the G0, DS13560 Rev 6 p. 93: only for a slow bus whose
/// boards have none, `docs/eddy-probe.md` "Firmware").
fn config(mode: EddyProbeBusMode) -> i2c::Config {
    let mut c = i2c::Config::default();
    c.frequency = Hertz(u32::from(mode.khz) * 1_000);
    c.timeout = Duration::from_micros(u64::from(bus::transaction_timeout_us(mode.khz)));
    #[cfg(not(chip_family = "f1"))]
    {
        c.scl_pullup = mode.internal_pull_ups;
        c.sda_pullup = mode.internal_pull_ups;
    }
    c
}
