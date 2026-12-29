// SPDX-License-Identifier: MIT OR Apache-2.0

//! Sends every frame it receives back, with an identifier one higher. A
//! transceiver is on GPIO0 (TX) and GPIO1 (RX), the bus runs at 1 Mbit/s.

#![no_std]
#![no_main]

use defmt::{info, warn};
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_rp::interrupt::{InterruptExt, Priority};
use embassy_rp::peripherals::PIO1;
use embassy_rp::{bind_interrupts, interrupt};
use panic_probe as _;
use rp_pio_can::{BusState, Can, Config, Frame, Id, InterruptHandler, StandardId};

bind_interrupts!(struct Irqs {
    PIO1_IRQ_1 => InterruptHandler<PIO1>;
});

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_rp::init(Default::default());
    // Above all others: an acknowledge has to be ready within 11 us.
    interrupt::TIMER_IRQ_0.set_priority(Priority::P1);
    interrupt::PIO1_IRQ_1.set_priority(Priority::P0);

    let dma = (p.DMA_CH0, p.DMA_CH1);
    let can = Can::new(
        p.PIO1,
        p.PIN_1,
        p.PIN_0,
        dma,
        Irqs,
        1_000_000,
        Config::default(),
    );
    let can = defmt::unwrap!(can);
    info!("on the bus");

    loop {
        let frame = can.receive().await;
        info!("{}", frame);
        let Id::Standard(id) = frame.id() else {
            continue;
        };
        let reply =
            StandardId::new(id.as_raw() + 1).and_then(|id| Frame::new_data(id, frame.data()));
        if let Some(reply) = reply
            && let Err(e) = can.try_send(&reply)
        {
            warn!("not sent: {}", e);
        }
        if can.state() == BusState::Off {
            can.recover();
        }
    }
}
