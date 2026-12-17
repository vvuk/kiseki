// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The TMC2209 driver task on the board's single-wire UART
//! (`uart-bus` mode `"single-wire-resistor"`; the SKR Pico: UART1, GPIO8
//! TX through 1 kOhm onto the drivers' PDN_UART line, GPIO9 RX tapping it,
//! addresses X 0, Y 2, Z 1, E 3; `docs/tmc2209.md`).
//!
//! The same scheme as the STM32 images' `drivers.rs` and `driver_bus.rs`:
//! one task takes a job from fw-core (`LinkCtx::take_driver_job`, under
//! the link lock), runs the shared transaction
//! (`kiseki_fw_core::tmc_uart_bus::transact`: recovery idle, own echo read
//! back and compared, the reply with its timeout) **without** the lock,
//! then hands the result back (`LinkCtx::finish_driver_job`), which
//! sends the reply. The motion interrupt never waits for the bus. The
//! UART runs in ordinary full-duplex mode (embassy-rp `BufferedUart`,
//! 8N1 at [`BAUD`]): the echo of every byte sent is in the receive
//! buffer, as on the STM32G0.

use crate::motion;
use crate::outbox::ChannelOutbox;
use embassy_rp::uart::{BufferedUart, Config};
use embassy_time::{Duration, Timer};
use kiseki_fw_core::tmc_uart_bus;

/// Bus baud rate: the STM32 images' (`driver_bus.rs`), inside the
/// TMC2209's range (9000 to fCLK/16 = 750 kBd at 12 MHz).
pub const BAUD: u32 = 115_200;

/// Poll interval while no job is queued.
const POLL: Duration = Duration::from_micros(500);

/// Receive and transmit buffers: a datagram is 8 bytes, its echo and a
/// reply 12 (the transaction drains at most 4 x 16 stale bytes).
static TX_BUF: static_cell::StaticCell<[u8; 32]> = static_cell::StaticCell::new();
static RX_BUF: static_cell::StaticCell<[u8; 32]> = static_cell::StaticCell::new();

/// Open the bus (a UART block and its TX and RX pins,
/// `board::driver_uart_parts!`) and serve driver jobs forever.
pub async fn run<T: embassy_rp::uart::Instance>(
    uart: embassy_rp::Peri<'static, T>,
    tx: embassy_rp::Peri<'static, impl embassy_rp::uart::TxPin<T>>,
    rx: embassy_rp::Peri<'static, impl embassy_rp::uart::RxPin<T>>,
    irqs: impl embassy_rp::interrupt::typelevel::Binding<
        T::Interrupt,
        embassy_rp::uart::BufferedInterruptHandler<T>,
    >,
) {
    let (Some(tx_buf), Some(rx_buf)) = (TX_BUF.try_init([0; 32]), RX_BUF.try_init([0; 32])) else {
        defmt::error!("driver task started twice: no driver bus");
        return;
    };
    let mut cfg = Config::default();
    cfg.baudrate = BAUD;
    let mut uart = BufferedUart::new(uart, tx, rx, irqs, tx_buf, rx_buf, cfg);
    defmt::info!(
        "driver bus {} (UART TX GPIO{}, RX GPIO{}) at {} baud, addresses {=[?]}",
        crate::board::DRIVER_BUS.0,
        crate::board::DRIVER_BUS.1,
        crate::board::DRIVER_BUS.2,
        BAUD,
        crate::board::DRIVER
    );
    loop {
        let _ = crate::outbox::wait_room(&motion::TX).await;
        let job = motion::with_link(|l| l.ctx.take_driver_job()).flatten();
        let Some(job) = job else {
            Timer::after(POLL).await;
            continue;
        };
        let r = tmc_uart_bus::transact::<_, BAUD>(&mut uart, job.driver.address, job.op()).await;
        if let Err(e) = r {
            defmt::debug!("driver: motor {} reg {:#x}: {}", job.motor, job.reg, &e);
        }
        let _ = crate::outbox::wait_room(&motion::TX).await;
        motion::with_link(|l| {
            let mut out = ChannelOutbox::new(&motion::TX);
            l.ctx.finish_driver_job(&l.hal, r, &mut out);
        });
    }
}
