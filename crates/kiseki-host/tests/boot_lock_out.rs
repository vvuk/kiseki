// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A device locked out at boot by a failed firmware check (`BootCheck`,
//! as `kiseki-fw-stm32/src/main.rs` does with the link up): it identifies,
//! reports the fault (again on every `ClearFault`), refuses motion,
//! enables and heating, and accepts bootloader entry.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_host::motion::segment_from_poly;
use kiseki_host::{Client, Event, HostError, World};
use kiseki_link::vlink::link_pair;
use kiseki_proto::*;
use kiseki_sim::{SimChannelSpec, SimConfig, SimThermalSpec, spawn_virtual};
use kiseki_thermal::plant::PlantParams;
use kiseki_thermal::sensor::{Curve, Divider};
use std::time::Duration;

const DETAIL: u32 = boot_check::detail(boot_check::CRYSTAL_BEFORE, 61_234);

#[test]
fn locked_out_at_boot_identifies_reports_refuses_and_enters_bootloader() {
    let clock = World::new(23);
    let (h, d) = link_pair(&clock, 255, 9);
    let divider = Divider {
        curve: Curve::builtin("epcos-b57560g104f").unwrap(),
        pullup: 4700.0,
        series: 0.0,
        bits: 12,
        oversample: 16,
    };
    let sim = spawn_virtual(
        d,
        SimConfig {
            thermal: SimThermalSpec {
                plants: vec![PlantParams::hotend()],
                channels: vec![SimChannelSpec {
                    divider: divider.clone(),
                    plant: Some(0),
                }],
                heaters: vec![Some(0)],
                pwm_outputs: vec![vec![0]],
                noise_codes: 1.0,
                seed: 5,
            },
            boot_lock_out: vec![Fault {
                source: FaultSource::System,
                code: FaultCode::BootCheck,
                severity: Severity::Shutdown,
                tick: 0,
                detail: DETAIL,
            }],
            ..SimConfig::default()
        },
    );
    let mut c = Client::new(h);
    let caps = c.identify().unwrap().caps;
    // The fault raised at boot arrives with the first exchanges.
    c.pump(Duration::from_millis(20)).unwrap();
    let is_boot = |e: &Event| matches!(e, Event::Fault(f) if f.code == FaultCode::BootCheck && f.detail == DETAIL);
    assert!(c.drain_events().iter().any(is_boot));
    // ClearFault clears nothing and sends the fault again.
    assert_eq!(c.clear_fault().unwrap(), None);
    c.pump(Duration::from_millis(5)).unwrap();
    assert!(c.drain_events().iter().any(is_boot));
    // Motion, enables, heating refused.
    let now = c.request::<GetClock>(&()).unwrap().tick;
    let r = c
        .request::<StartStream>(&StreamStart {
            motor: 0,
            seq: 0,
            start: now.wrapping_add(200_000),
            end: false,
            segment: segment_from_poly(0.05, 0.0, 0.0, 1 << 24),
        })
        .unwrap();
    assert_eq!(r, Err(EnqueueError::Faulted));
    // No driver can be attached, so none can be enabled.
    assert_eq!(
        c.request::<DriverAttachEp>(&DriverAttach {
            motor: 0,
            kind: DriverKind::Tmc2209,
            address: 0,
        })
        .unwrap(),
        Err(DriverError::Faulted)
    );
    for m in 0..caps.motors {
        let r = c.enable_motor(m, true);
        assert!(
            matches!(
                r,
                Err(HostError::Enable(EnableError::Faulted) | HostError::NotConfigured(_))
            ),
            "{r:?}"
        );
    }
    let raw = |t: f64| divider.raw(t).round() as u16;
    let hc = HeaterConfig {
        heater: 0,
        channel: 0,
        rising: false,
        raw_min: raw(325.0),
        raw_max: raw(-10.0),
        raw_hot: raw(285.0),
        max_duty: u16::MAX,
        pwm_period_ms: 100,
        max_jump: 4000,
        stuck_reports: 240,
        runaway: RunawayRule {
            min_duty: 58_000,
            window_ms: 30_000,
            min_rise: 16,
        },
    };
    assert_eq!(
        c.request::<HeaterConfigEp>(&hc).unwrap(),
        Err(ThermalError::Faulted)
    );
    // The way out.
    let ack = c
        .request::<BootloaderEnterEp>(&BootloaderEnter {
            magic: BOOTLOADER_MAGIC,
        })
        .unwrap()
        .unwrap();
    assert_eq!(ack.kind, BootloaderKind::Simulated);
    let _ = sim.stop();
}
