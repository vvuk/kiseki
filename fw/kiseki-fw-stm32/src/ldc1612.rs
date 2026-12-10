// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! LDC1612 eddy probe driver: the shared sampling task
//! (`kiseki_fw_support::ldc1612_task`, host-tested) on this crate's bus
//! ([`crate::i2c_bus::Port`]) and device lock (`docs/eddy-probe.md`).
//!
//! A thread-mode task, never the motion interrupt. The hand-off below
//! takes the device lock at the `EddyProbe` lateness site for a few µs per
//! call; each reading is stamped with the device tick read before the
//! lock (waiting for a motion tick in progress neither lengthens the
//! hold nor skews the stamp).

use crate::board;
use crate::hal::TickTimer;
use crate::i2c_bus::Port;

use crate::motion;
use crate::outbox::ChannelOutbox;
use crate::sites::Site;
use defmt::info;
use kiseki_fw_support::ldc1612_task::{self as task, BusPort, EddyProbeLink, PollTime};
use kiseki_proto::{EddyProbeConfig, EddyProbeConfigResult, EddyProbeReading};

/// EddyProbe index this task samples.
const EDDY_PROBE: u8 = 0;

struct Link;

impl EddyProbeLink for Link {
    fn take_job(&mut self) -> Option<EddyProbeConfig> {
        motion::with_link_at(Site::EddyProbe, |l| l.ctx.take_eddy_probe_job())
            .flatten()
            .map(|j| j.cfg)
    }

    fn config(&mut self) -> Option<EddyProbeConfig> {
        motion::with_link_at(Site::EddyProbe, |l| l.ctx.eddy_probe_config(EDDY_PROBE)).flatten()
    }

    fn push(&mut self, reading: EddyProbeReading, poll: Option<PollTime>) {
        let tick = TickTimer::now_raw();
        motion::with_link_at(Site::EddyProbe, |l| {
            l.ctx.eddy_probe_sample(EDDY_PROBE, tick, reading);
            if let Some(t) = poll {
                l.ctx
                    .eddy_probe_poll_time(EDDY_PROBE, t.dur_us, t.interval_us);
            }
        });
    }

    fn holds_dma(&mut self) -> bool {
        // Always, unless the image shares the DMA channels with the
        // accelerometer (K-553).
        !cfg!(shared_sensor_dma)
            || motion::with_link_at(Site::EddyProbe, |l| l.ctx.eddy_probe_holds_dma(&l.hal))
                .unwrap_or(false)
    }

    async fn finish(&mut self, r: EddyProbeConfigResult) {
        // A session end cancelled the job: finishing it is then a no-op.
        let _ = crate::outbox::wait_room(&motion::TX).await;
        motion::with_link_at(Site::EddyProbe, |l| {
            let mut out = ChannelOutbox::new(&motion::TX);
            l.ctx.finish_eddy_probe_job(r, &mut out);
        });
    }
}

/// The sampling task (never returns).
#[cfg(not(shared_sensor_dma))]
pub async fn run(port: Port) -> ! {
    run_on(port).await
}

/// The sampling task (never returns), its DMA channels shared with the
/// accelerometer (K-553).
#[cfg(shared_sensor_dma)]
pub async fn run(port: Port<'_>) -> ! {
    run_on(port).await
}

async fn run_on(mut port: impl BusPort) -> ! {
    let (name, scl_name, sda_name) = board::EDDY_PROBE_BUS;
    info!("ldc1612 bus {} (SCL {}, SDA {})", name, scl_name, sda_name);
    task::run(&mut port, &mut Link, &board::EDDY_PROBE_BUILT).await
}
