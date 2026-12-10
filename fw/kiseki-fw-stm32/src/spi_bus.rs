// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The build's accelerometer SPI bus as the shared accelerometer task's
//! `SpiDevice` (`accelerometer`, on the bus `spi-bus` names, `board::ACCEL_BUS`; the task and
//! its tests are `kiseki_fw_support::accel_task`).
//!
//! [`open`] builds the embassy-stm32 async SPI master once (DMA for both
//! directions, no SPI interrupt), mode 3 at the fastest clock the SPI's
//! divider makes at or below the chip's `SPI_HZ` (`board::AccelChip`,
//! 4 MHz for both chips; `kiseki_fw_support::accel_chip::spi_clock_at_most`):
//! STM32G0B1, the 64 MHz bus clock / 16 = 4 MHz; STM32F103, SPI2 on APB1
//! (DS5792 Rev 13, Table 20, p. 56; RM0008 Rev 21, section 7.3.8, SPI2EN,
//! p. 116) at 36 MHz / 16 = 2.25 MHz, on the 64 MHz fallback tree 32 MHz /
//! 8 = 4 MHz. Chip
//! select as a push-pull GPIO, high (idle) from the start. The DMA
//! channels are `board.rs`'s (`kiseki_fw_support::tables::accelerometer_render`).
//! On the F1 the pins' AFIO remap is embassy's (SPI2 has one pin set). [`Dev`] drives
//! chip select low for one transaction and high again when it ends, also
//! when the transaction future is dropped mid-flight (the task's timeout):
//! the guard's `Drop` releases it, and the next transfer starts from a
//! disabled peripheral (embassy's `transfer_inner` clears SPE and flushes
//! the receive FIFO before it starts).
//!
//! With the eddy probe's I2C2 in the same F103 image (`shared_sensor_dma`,
//! K-553) SPI2's DMA channels (DMA1 4 RX, 5 TX) are the I2C's too:
//! [`SharedPort`] then builds the SPI master each time the task has work,
//! from the channels it takes out of the image's `DmaShare`, and gives
//! them back when the task is idle (`kiseki_fw_support::accel_task::SpiPort`).
//! Chip select stays a GPIO output, high, the whole time. SCK, MISO and
//! MOSI do not: dropping the embassy `Spi` puts them in analog mode
//! (embassy-stm32 0.6.0 `gpio.rs`, `Flex::drop`), so they float between
//! periods of use. With CS high the chip ignores SPI; only until the
//! first configuration writes CTRL2 `I2C_DISABLE` is the LIS2DW12's I2C
//! interface live on those floating lines (SCL/SDA are its SCK/MOSI), and
//! traffic matching its address there is improbable (K-553 review note 5;
//! hardware test 361).
//!
//! Only `TransferInPlace` is served (the task uses nothing else); any other
//! operation is refused with `ErrorKind::Other`, which the task treats as
//! a bus error.

use crate::board;
use embassy_stm32::gpio::{Level, Output, Speed};
use embassy_stm32::mode::Async;
use embassy_stm32::spi::{self, Spi};
use embassy_stm32::time::Hertz;
use kiseki_fw_support::accel_chip::AccelChip;
use kiseki_fw_support::accel_task::spi::{ErrorKind, ErrorType, Operation, SpiDevice};

/// The SPI master and its chip-select line.
#[cfg(not(shared_sensor_dma))]
pub struct Dev {
    spi: Spi<'static, Async, spi::mode::Master>,
    cs: Output<'static>,
}

/// Chip select back high when dropped (end of the transaction, or the
/// transaction future dropped by a timeout).
struct Deselect<'a>(&'a mut Output<'static>);

impl Drop for Deselect<'_> {
    fn drop(&mut self) {
        self.0.set_high();
    }
}

#[cfg(not(shared_sensor_dma))]
impl ErrorType for Dev {
    type Error = ErrorKind;
}

#[cfg(not(shared_sensor_dma))]
impl SpiDevice for Dev {
    async fn transaction(&mut self, ops: &mut [Operation<'_, u8>]) -> Result<(), ErrorKind> {
        let Dev { spi, cs } = self;
        transaction(spi, cs, ops).await
    }
}

/// One transaction with chip select low.
async fn transaction(
    spi: &mut Spi<'_, Async, spi::mode::Master>,
    cs: &mut Output<'static>,
    ops: &mut [Operation<'_, u8>],
) -> Result<(), ErrorKind> {
    cs.set_low();
    let _cs = Deselect(cs);
    for op in ops.iter_mut() {
        match op {
            Operation::TransferInPlace(buf) => spi
                .transfer_in_place(buf)
                .await
                .map_err(|_| ErrorKind::Other)?,
            _ => return Err(ErrorKind::Other),
        }
    }
    Ok(())
}

/// Mode 3 at the chip's clock (see the module doc).
fn config() -> spi::Config {
    let mut c = spi::Config::default();
    c.mode = spi::MODE_3;
    // The SPI's kernel clock (its APB clock), as embassy computes the
    // divider from it.
    let hz = kiseki_fw_support::accel_chip::spi_clock_at_most(
        embassy_stm32::rcc::frequency::<board::AccelSpi>().0,
        board::AccelChip::SPI_HZ,
    );
    defmt::info!("{}: SPI clock {=u32} Hz", board::AccelChip::NAME, hz);
    c.frequency = Hertz(hz);
    // CPOL = 1, CPHA = 1 (ADXL345 Rev. 0 p. 8; LIS2DW12 DS11811 Rev 9
    // p. 29), the constants the chip modules' tests check; the clock under
    // the chip's maximum.
    const _: () = assert!(
        board::AccelChip::SPI_CPOL_IDLE_HIGH
            && board::AccelChip::SPI_CPHA_SECOND_EDGE
            && board::AccelChip::SPI_HZ <= board::AccelChip::SPI_MAX_HZ
    );
    c
}

/// The accelerometer's bus with its DMA channels shared with the eddy
/// probe's I2C (K-553): the SPI master exists only while the task has
/// work and holds the channels.
#[cfg(shared_sensor_dma)]
pub struct SharedPort<'s> {
    spi: embassy_stm32::Peri<'static, board::AccelSpi>,
    sck: embassy_stm32::Peri<'static, board::AccelSck>,
    miso: embassy_stm32::Peri<'static, board::AccelMiso>,
    mosi: embassy_stm32::Peri<'static, board::AccelMosi>,
    cs: Output<'static>,
    dma: kiseki_fw_support::sensor_dma::Claim<'s, board::SensorDma>,
}

/// The SPI master for one period of use and the chip select.
#[cfg(shared_sensor_dma)]
pub struct SharedDev<'a> {
    spi: Spi<'a, Async, spi::mode::Master>,
    cs: &'a mut Output<'static>,
}

#[cfg(shared_sensor_dma)]
impl ErrorType for SharedDev<'_> {
    type Error = ErrorKind;
}

#[cfg(shared_sensor_dma)]
impl SpiDevice for SharedDev<'_> {
    async fn transaction(&mut self, ops: &mut [Operation<'_, u8>]) -> Result<(), ErrorKind> {
        transaction(&mut self.spi, self.cs, ops).await
    }
}

#[cfg(shared_sensor_dma)]
impl<'s> SharedPort<'s> {
    /// From `board::accel_parts!` and the image's `DmaShare` (chip select
    /// high, idle, from now on).
    pub fn new(
        p: board::AccelParts,
        dma: &'s kiseki_fw_support::sensor_dma::DmaShare<board::SensorDma>,
    ) -> Self {
        Self {
            spi: p.spi,
            sck: p.sck,
            miso: p.miso,
            mosi: p.mosi,
            cs: Output::new(p.cs, Level::High, Speed::VeryHigh),
            dma: kiseki_fw_support::sensor_dma::Claim::new(
                dma,
                kiseki_fw_support::sensor_dma::Sensor::Accel,
            ),
        }
    }
}

#[cfg(shared_sensor_dma)]
impl kiseki_fw_support::accel_task::SpiPort for SharedPort<'_> {
    type Dev<'a>
        = SharedDev<'a>
    where
        Self: 'a;
    /// The SPI master built from the channels (SPI2: RX DMA1 channel 4,
    /// TX channel 5), `None` while the eddy probe holds them.
    fn open(&mut self) -> Option<SharedDev<'_>> {
        let SharedPort {
            spi,
            sck,
            miso,
            mosi,
            cs,
            dma,
        } = self;
        let (rx, tx) = dma.get().ok()?;
        let spi = Spi::new(
            spi.reborrow(),
            sck.reborrow(),
            mosi.reborrow(),
            miso.reborrow(),
            tx.reborrow(),
            rx.reborrow(),
            board::AccelIrqs,
            config(),
        );
        Some(SharedDev { spi, cs })
    }
    fn release(&mut self) {
        self.dma.release();
    }
}

/// Build the bus from `board::accel_parts!` (once, at task start).
#[cfg(not(shared_sensor_dma))]
pub fn open(p: board::AccelParts) -> Dev {
    let c = config();
    let cs = Output::new(p.cs, Level::High, Speed::VeryHigh);
    let spi = Spi::new(
        p.spi,
        p.sck,
        p.mosi,
        p.miso,
        p.tx,
        p.rx,
        board::AccelIrqs,
        c,
    );
    Dev { spi, cs }
}
