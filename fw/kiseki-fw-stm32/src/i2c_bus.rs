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
//! decision 2026-12-02), wrapped in [`Bus`]. Embassy's `Config::timeout` (the
//! task's per-transfer bound, `i2c::transaction_timeout_us`) bounds the v2
//! driver's own busy waits on BUSY/START inside a transfer; the task bounds
//! every transfer future with the same value. Building the driver resets the
//! peripheral (`rcc.enable_and_reset_without_stop`, embassy-stm32 0.6.0
//! `i2c/mod.rs:224`), and a transfer future dropped mid-flight disables its
//! DMA requests and interrupts (`i2c/v2.rs`, `OnDrop`).
//!
//! Dropping embassy's driver only gates the peripheral's clock
//! (`I2CDropGuard::drop`, `rcc.disable_without_stop`, `i2c/mod.rs:124`); it
//! leaves the peripheral enabled (CR1.PE set). On the STM32F103 that broke
//! the next driver (K-617, bench 2026-12-10, Sovol Zero toolhead): its
//! first transfer got a NACK on the LDC1612's address although the bus was
//! idle at the drop and the next `I2c::new` had reset the peripheral; the
//! second transfer on the same driver was acknowledged. Writing CR1 = 0
//! before the drop cured it (an empirical cure: embassy's `I2c::new` resets
//! the peripheral, yet the first transfer NACKed; why is not established).
//! So [`Bus`] writes CR1 to its reset value (PE off) in its `Drop`, before
//! embassy's driver drops, on every session end (idle, failed, mode
//! switch) and after a transfer the task gave up on. The same on every
//! chip family where the bus is built (G0 and F1; ksk-19g5 re-checks the
//! others): on the G0 (v2) PE = 0 releases SCL and SDA and puts the state
//! machines and status bits back to reset (RM0444 Rev 6, 32.9.1, p. 971),
//! which is what a driver about to lose its clock wants. On the F1 (v1) PE
//! cleared during a communication takes effect only at its end (RM0008
//! Rev 21, 26.6.1, p. 774), and a communication can still be open at the
//! drop on two paths: a transfer cut off by the timeout, and a NACK, where
//! embassy has set STOP and returned but the STOP may not be on the wire
//! yet (the task drops the driver at once; writing CR1 = 0 may withdraw
//! the request, and the clock is gated right after). Neither recovers by
//! the write: the task follows both with the bus clear (the pins as GPIOs,
//! clocked free) and the next driver's RCC reset, as before the fix, which
//! is what leaves a clean bus and peripheral. The NACK case was not
//! captured on the bench (hwtest 368's 100 kHz run passed). What the
//! enabled, unclocked peripheral did on the wire was not observed (no
//! logic analyser on that bench).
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
//! ([`BusPort::release`]). Before every driver on the F1, `open` runs
//! the I2C errata's busy-flag GPIO sequence and a full 9-clock bus
//! recovery on the pins (`f1_bring_up`, K-614).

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
use kiseki_fw_support::ldc1612_task::i2c::{ErrorType, I2c as BusI2c, Operation};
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

/// Embassy's driver, disabled before it is dropped (see the module docs,
/// K-617). The wrapper adds no state: the registers are a constant.
pub struct Bus<'a>(I2c<'a, Async, i2c::Master>);

impl Drop for Bus<'_> {
    fn drop(&mut self) {
        // CR1 to its reset value: PE off (and ACK, interrupt and DMA
        // enables with it), while the clock is still on; embassy's drop
        // (the field, after this) then gates the clock.
        board::EDDY_PROBE_I2C_REGS.cr1().write(|_| {});
    }
}

impl ErrorType for Bus<'_> {
    type Error = i2c::Error;
}

// Forwarding by returning embassy's futures themselves: an `async fn`
// here would wrap each in a future of its own that keeps the arguments,
// and the eddy task's static future would grow by that (24 B on the
// F103, where every byte of static RAM comes off the stack, K-621).
impl BusI2c for Bus<'_> {
    fn read(
        &mut self,
        address: u8,
        read: &mut [u8],
    ) -> impl Future<Output = Result<(), i2c::Error>> {
        BusI2c::read(&mut self.0, address, read)
    }
    fn write(&mut self, address: u8, write: &[u8]) -> impl Future<Output = Result<(), i2c::Error>> {
        BusI2c::write(&mut self.0, address, write)
    }
    fn write_read(
        &mut self,
        address: u8,
        write: &[u8],
        read: &mut [u8],
    ) -> impl Future<Output = Result<(), i2c::Error>> {
        BusI2c::write_read(&mut self.0, address, write, read)
    }
    fn transaction(
        &mut self,
        address: u8,
        operations: &mut [Operation<'_>],
    ) -> impl Future<Output = Result<(), i2c::Error>> {
        BusI2c::transaction(&mut self.0, address, operations)
    }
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
    type Bus<'a> = Bus<'a>;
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
        = Bus<'a>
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

/// STM32F1 bring-up before every driver (K-614): the errata's busy-flag
/// GPIO sequence (ST ES0340 Rev 17 section 2.9.7 p. 23, ES096 Rev 15
/// section 2.8.7 p. 20: `bus::busy_flag_sequence`, steps 2 to 11, with
/// half-bit delays) and then the full 9-clock bus recovery and STOP
/// (`bus::recover_full`), on the pins as open-drain GPIOs, so the
/// peripheral's analog filters have seen both lines move and every device
/// on the bus is idle before the peripheral is enabled. Step 1 (PE off)
/// holds here: the peripheral was never enabled since boot, or the
/// previous driver's drop wrote CR1 = 0 ([`Bus`]'s `Drop`, K-617) and
/// gated its clock, and `I2c::new` resets it
/// through RCC before configuring it.
///
/// Steps 12 to 15 are embassy-stm32 0.6.0's constructor (`i2c/mod.rs`
/// `I2c::new` and `new_inner`, `i2c/v1.rs` `init`), in the errata's order:
/// the pins to alternate-function open drain (`new_pin!`, step 12), then
/// `rcc.enable_and_reset_without_stop` (an RCC reset the errata does not
/// ask for; harmless), PE cleared, SWRST set and cleared (steps 13, 14),
/// the timing registers, then PE set (step 15).
///
/// The recovery runs even when the errata sequence fails (a line held low
/// by a device mid-byte is what the 9 clocks free). A failure is only
/// logged: the driver is built anyway, and a bus that still does not work
/// fails its first transfer, which the task reports and retries after its
/// usual pause.
#[cfg(chip_family = "f1")]
fn f1_bring_up(
    scl: &mut Peri<'static, board::EddyProbeScl>,
    sda: &mut Peri<'static, board::EddyProbeSda>,
) {
    // No internal pull-ups on an F1 pin in these modes (module docs).
    let mut l = lines(scl, sda, false);
    let errata = bus::busy_flag_sequence(&mut l);
    let clear = bus::recover_full(&mut l);
    if errata != bus::Recovery::Free || clear != bus::Recovery::Free {
        defmt::warn!(
            "i2c bring-up: errata sequence {}, bus clear {}",
            errata,
            clear
        );
    }
}

/// The driver at `mode` (see [`BusPort::open`]); `None` while the shared
/// DMA channels are not held.
#[cfg(not(shared_sensor_dma))]
fn open(p: &mut Port, mode: EddyProbeBusMode) -> Option<Bus<'_>> {
    let c = config(mode);
    #[cfg(chip_family = "f1")]
    f1_bring_up(&mut p.scl, &mut p.sda);
    let Port {
        i2c,
        scl,
        sda,
        tx,
        rx,
    } = p;
    Some(Bus(I2c::new(
        i2c.reborrow(),
        scl.reborrow(),
        sda.reborrow(),
        tx.reborrow(),
        rx.reborrow(),
        board::EddyProbeIrqs,
        c,
    )))
}

#[cfg(shared_sensor_dma)]
fn open<'a>(p: &'a mut Port<'_>, mode: EddyProbeBusMode) -> Option<Bus<'a>> {
    let c = config(mode);
    let Port { i2c, scl, sda, dma } = p;
    let (tx, rx) = dma.get().ok()?;
    #[cfg(chip_family = "f1")]
    f1_bring_up(scl, sda);
    Some(Bus(I2c::new(
        i2c.reborrow(),
        scl.reborrow(),
        sda.reborrow(),
        tx.reborrow(),
        rx.reborrow(),
        board::EddyProbeIrqs,
        c,
    )))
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
