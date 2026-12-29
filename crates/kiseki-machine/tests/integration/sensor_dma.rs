// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The eddy probe and the accelerometer on one STM32F103 toolhead, whose
//! I2C2 and SPI2 share DMA1 channels 4 and 5 (K-553, user decision
//! 2026-12-09: one sensor at a time), end to end on the simulator in
//! virtual time: the Ender 3 eddy config with its eddy probe on a Sovol
//! Zero toolhead that also reads its LIS2DW12
//! (`configs/sim/ender3-zero-toolhead.kdl`).
//!
//! * Z homes on the eddy probe (the host holds the eddy stream on through
//!   the homing, so the device samples and arms), and a point is probed;
//!   afterwards the eddy probe holds nothing and the accelerometer
//!   configures and streams.
//! * While the accelerometer streams, eddy Z homing and probing are
//!   refused with an error naming the accelerometer, nothing moves, and
//!   the stream runs on; once it stops, both work again.
//! * While an eddy stream is on, the accelerometer's configuration and
//!   stream start are refused naming the eddy probe.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::{Axis, PrinterConfig};
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::{Machine, State};
use kiseki_proto::{AccelConfig, AccelKind, AccelRange, AccelRate};

fn config_zero() -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(root().join("configs/sim/ender3-zero-toolhead.kdl"), &opts()).unwrap(),
    )
}

/// A bit-banged accelerometer uses no DMA: the device shares nothing.
#[test]
fn a_bit_banged_accelerometer_shares_no_dma() {
    for (bit_banged, shared) in [(false, true), (true, false)] {
        let mut cfg = config_zero();
        cfg.accelerometers[0].bit_banged = bit_banged;
        let dev = cfg.accelerometers[0].device;
        let (m, _sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 30.0]));
        m.with_devices(|d, _| assert_eq!(d[dev].info.caps.sensor_dma_shared, shared));
    }
}

struct Rig {
    m: Machine,
    _sim: SimPrinter,
    /// The toolhead device (eddy probe and accelerometer).
    dev: usize,
}

fn rig() -> Rig {
    // Without the hop, so that a refused Z homing has moved nothing.
    let cfg = no_z_hop(config_zero());
    let dev = cfg.eddy_probe.as_ref().unwrap().device;
    assert_eq!(cfg.accelerometers[0].device, dev);
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 30.0]));
    Rig { m, _sim: sim, dev }
}

impl Rig {
    fn configure_accel(&self) -> Result<(), String> {
        let dev = self.dev;
        self.m.with_devices(|d, _| {
            d[dev]
                .client
                .configure_accel(&AccelConfig {
                    accel: 0,
                    kind: AccelKind::Lis2dw12,
                    rate: AccelRate::Hz1600,
                    range: AccelRange::G16,
                })
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
    }

    fn accel_start(&self) -> Result<u8, String> {
        let dev = self.dev;
        self.m
            .with_devices(|d, _| d[dev].client.accel_start(0, 60).map_err(|e| e.to_string()))
    }

    fn accel_stop(&self) {
        let dev = self.dev;
        self.m
            .with_devices(|d, _| d[dev].client.accel_stop(0))
            .unwrap();
    }

    fn eddy_stream(&self, decimate: u16) -> Result<(), String> {
        let dev = self.dev;
        self.m.with_devices(|d, _| {
            d[dev]
                .client
                .eddy_probe_stream(0, decimate)
                .map_err(|e| e.to_string())
        })
    }
}

#[test]
fn eddy_homing_and_probing_then_the_accelerometer_one_at_a_time() {
    let r = rig();
    r.m.home(&[]).unwrap();
    assert_eq!(r.m.homed(), [true, true, true]);
    let p = r.m.probe_point(117.5, 117.5).unwrap();
    println!("{p:?}");
    // Both done: the eddy probe holds nothing; the accelerometer runs.
    r.configure_accel().unwrap();
    r.accel_start().unwrap();
    // While it streams: eddy Z homing and probing are refused naming it,
    // with nothing moved and nothing faulted.
    let e = r.m.home(&[Axis::Z]).unwrap_err().to_string();
    assert!(e.contains("accelerometer") && e.contains("in use"), "{e}");
    assert_eq!(r.m.state(), State::Ready, "{e}");
    let e = r.m.probe_point(117.5, 117.5).unwrap_err().to_string();
    assert!(e.contains("accelerometer") && e.contains("in use"), "{e}");
    assert_eq!(r.m.state(), State::Ready, "{e}");
    // The eddy stream itself too; a stream stop never is.
    let e = r.eddy_stream(4).unwrap_err();
    assert!(e.contains("accelerometer"), "{e}");
    r.eddy_stream(0).unwrap();
    // Stopped: the eddy probe works again.
    r.accel_stop();
    r.m.home(&[Axis::Z]).unwrap();
    r.m.probe_point(117.5, 117.5).unwrap();
}

#[test]
fn an_eddy_stream_refuses_the_accelerometer_naming_it() {
    let r = rig();
    r.configure_accel().unwrap();
    r.eddy_stream(4).unwrap();
    let e = r.configure_accel().unwrap_err();
    assert!(e.contains("eddy probe") && e.contains("in use"), "{e}");
    let e = r.accel_start().unwrap_err();
    assert!(e.contains("eddy probe") && e.contains("in use"), "{e}");
    r.eddy_stream(0).unwrap();
    r.accel_start().unwrap();
    r.accel_stop();
}
