// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Accelerometer driver: the shared sampling task
//! (`kiseki_fw_support::accel_task`, host-tested) for the build's chip
//! (`board::AccelChip`, from the board resource's `kind=`: the ADXL345 or
//! the LIS2DW12) on this crate's SPI bus ([`crate::spi_bus`]) and link lock
//! (`docs/resonance-measurement-proposal.md` "As built: slice 5" and
//! "LIS2DW12").
//!
//! A thread-mode task, never the motion interrupt. Each hand-off below
//! takes the link lock (site `Other`) for a few µs: one FIFO entry stored
//! in fw-core's batch buffers (`LinkCtx::accel_push`, constant work), a
//! job taken or finished, the stream state copied. SPI transfers, the read
//! tick and log lines are outside the lock. The read tick is taken before
//! each entry's transfer starts, as fw-core's batch `tick` means.

use crate::board::AccelChip as Chip;
use crate::hal::TickTimer;
use crate::motion;
use crate::outbox::ChannelOutbox;
use crate::sites::Site;
use kiseki_fw_support::accel_chip::AccelChip;
use kiseki_fw_support::accel_task::{self as task, AccelLink, Run};
use kiseki_proto::{AccelConfig, AccelConfigResult, AccelStatus};

/// Accelerometer index this task reads.
const ACCEL: u8 = 0;

struct Link;

impl AccelLink for Link {
    fn take_job(&mut self) -> Option<AccelConfig> {
        motion::with_link_at(Site::Other, |l| l.ctx.take_accel_job(&mut l.hal))
            .flatten()
            .map(|j| j.cfg)
    }

    fn run(&mut self) -> Option<Run> {
        motion::with_link_at(Site::Other, |l| l.ctx.accel_run(&mut l.hal, ACCEL))
            .flatten()
            .map(|r| Run {
                cfg: r.cfg,
                run: r.run,
            })
    }

    fn tick(&mut self) -> u32 {
        TickTimer::now_raw()
    }

    fn push(&mut self, tick: u32, left: u8, raw: [u8; 6]) {
        motion::with_link_at(Site::Other, |l| {
            l.ctx.accel_push(&mut l.hal, ACCEL, tick, left, raw);
        });
    }

    fn event(&mut self, status: AccelStatus) {
        if status != AccelStatus::Overflow {
            defmt::warn!("{}: stream ended: {}", Chip::NAME, status);
        }
        motion::with_link_at(Site::Other, |l| {
            l.ctx.accel_event(&mut l.hal, ACCEL, status);
        });
    }

    async fn finish(&mut self, r: AccelConfigResult) {
        match &r {
            Ok(_) => defmt::info!("{}: configured", Chip::NAME),
            Err(_e) => defmt::warn!("{}: configuration failed: {}", Chip::NAME, _e),
        }
        // The session ended meanwhile: finishing is then a no-op.
        let _ = crate::outbox::wait_room(&motion::TX).await;
        motion::with_link_at(Site::Other, |l| {
            let mut out = ChannelOutbox::new(&motion::TX);
            l.ctx.finish_accel_job(&mut l.hal, r, &mut out);
        });
    }
}

/// Log the bus this image reads.
fn hello() {
    let (name, sck, miso, mosi, cs) = crate::board::ACCEL_BUS;
    defmt::info!(
        "{} on {} (SCK {}, MISO {}, MOSI {}, CS {})",
        Chip::NAME,
        name,
        sck,
        miso,
        mosi,
        cs
    );
}

/// The sampling task (never returns).
#[cfg(not(shared_sensor_dma))]
pub async fn run(parts: crate::board::AccelParts) -> ! {
    hello();
    let mut dev = crate::spi_bus::open(parts);
    task::run::<Chip, _, _>(&mut dev, &mut Link).await
}

/// The sampling task (never returns), its DMA channels shared with the
/// eddy probe's I2C (K-553): the bus is built while there is work.
#[cfg(shared_sensor_dma)]
pub async fn run(
    parts: crate::board::AccelParts,
    dma: &kiseki_fw_support::sensor_dma::DmaShare<crate::board::SensorDma>,
) -> ! {
    hello();
    let mut port = crate::spi_bus::SharedPort::new(parts, dma);
    task::run_port::<Chip, _, _>(&mut port, &mut Link).await
}
