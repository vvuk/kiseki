// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The firmware's motion-interrupt overrun guard, as the host sees it: an
//! injected trip (`SimHandle::inject_tick_overrun`) stops a running move,
//! releases every driver, latches `TickOverrun` (Shutdown) for good, and
//! leaves the device reachable: identify answers, motion and enables are
//! refused, `ClearFault` clears nothing, and bootloader entry works.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_host::motion::segment_from_poly;
use kiseki_host::{Client, Event, HostError, World};
use kiseki_link::canlink::CanLink;
use kiseki_link::vlink::{VirtualCan, can_pair};
use kiseki_proto::*;
use kiseki_sim::{SimConfig, SimHandle, SimThermalSpec, spawn_virtual};
use std::time::Duration;

const HOST_TX: u32 = 0x100;
const DEV_TX: u32 = 0x101;

fn setup() -> (Client<CanLink<VirtualCan>>, SimHandle) {
    let clock = World::new(17);
    let (h, d) = can_pair(&clock, 5);
    let sim = spawn_virtual(
        CanLink::with_clock(d, DEV_TX, HOST_TX, clock.clone()),
        SimConfig {
            // One PWM output (no plant): `pwm/set` after the trip must
            // leave it off.
            thermal: SimThermalSpec {
                pwm_outputs: vec![vec![]],
                ..SimThermalSpec::default()
            },
            ..SimConfig::default()
        },
    );
    let mut c = Client::new(CanLink::with_clock(h, HOST_TX, DEV_TX, clock));
    let caps = c.identify().unwrap().caps;
    kiseki_host::tmc2209::setup_all(&mut c, &kiseki_host::tmc2209::Settings::new(0.11, 0.5))
        .unwrap();
    for m in 0..caps.motors {
        assert!(c.enable_motor(m, true).unwrap().enabled);
    }
    (c, sim)
}

fn start(c: &mut Client<CanLink<VirtualCan>>, seq: u8) -> EnqueueResult {
    let now = c.request::<GetClock>(&()).unwrap().tick;
    c.request::<StartStream>(&StreamStart {
        motor: 0,
        seq,
        start: now.wrapping_add(200_000),
        end: false,
        segment: segment_from_poly(0.05, 0.0, 0.0, 1 << 24),
    })
    .unwrap()
}

#[test]
fn injected_overrun_latches_refuses_and_stays_reachable() {
    let (mut c, sim) = setup();
    let clk = c.clock().clone();
    assert!(start(&mut c, 0).is_ok());
    let t0 = clk.now();
    while sim.outputs().steps[0] < 50 {
        assert!(clk.elapsed(t0) < Duration::from_secs(1), "never moved");
        clk.sleep(Duration::from_millis(1));
    }
    sim.inject_tick_overrun();
    clk.sleep(Duration::from_millis(5));
    // Stopped and released.
    let a = sim.outputs().steps[0];
    clk.sleep(Duration::from_millis(50));
    assert_eq!(sim.outputs().steps[0], a, "still stepping");
    assert!(sim.outputs().enabled.iter().all(|e| !*e), "driver still on");
    // The fault arrives within the 10 ms pump below, with no exchange
    // needed (the tripped interrupt still wakes L's transmit path,
    // ksk-dhie step 3); then the device is reachable.
    c.pump(Duration::from_millis(10)).unwrap();
    let ev = c.drain_events();
    let caps = c.identify().unwrap().caps;
    assert!(
        ev.iter().any(|e| matches!(e, Event::Fault(f)
            if f.code == FaultCode::TickOverrun
                && f.severity == Severity::Shutdown
                && f.source == FaultSource::System)),
        "{ev:?}"
    );
    // Refused: motion, enables. ClearFault clears nothing.
    assert_eq!(start(&mut c, 1), Err(EnqueueError::Faulted));
    for m in 0..caps.motors {
        assert!(matches!(
            c.enable_motor(m, true),
            Err(HostError::Enable(EnableError::Faulted))
        ));
    }
    assert_eq!(c.clear_fault().unwrap(), None);
    assert_eq!(start(&mut c, 2), Err(EnqueueError::Faulted));
    // Configuration is refused at the source, not just overridden by the
    // pin re-forcing: PWM outputs, driver attach/register/configured, probes,
    // sensors.
    assert_eq!(
        c.request::<PwmConfigEp>(&PwmConfig {
            output: 0,
            link: None
        })
        .unwrap(),
        Err(ThermalError::Faulted)
    );
    c.send_topic::<PwmSetTopic>(&PwmSet {
        output: 0,
        duty: u16::MAX,
    })
    .unwrap();
    // The PWM output pin stays off (several PWM periods later). Like the firmware,
    // the sim stops ticking a tripped device, so this end-to-end check
    // cannot tell a refused command from an unticked one; the refusal
    // itself is tested in fw-core
    // (`tests_thermal::refused_requests_after_a_trip_have_no_effect`).
    clk.sleep(Duration::from_millis(50));
    let out = sim.thermal().lock().unwrap().pwm_on.clone();
    assert_eq!(out, vec![false], "pwm/set after the trip drove the output");
    assert_eq!(
        c.request::<InputConfigEp>(&InputConfig {
            input: 0,
            pull: Some(InputPull::Up),
        })
        .unwrap(),
        Err(InputConfigError::Faulted)
    );
    assert_eq!(
        c.request::<DriverAttachEp>(&DriverAttach {
            motor: 0,
            kind: DriverKind::Tmc2209,
            address: 0,
        })
        .unwrap(),
        Err(DriverError::Faulted)
    );
    assert_eq!(
        c.request::<DriverConfiguredEp>(&DriverConfigured {
            motor: 0,
            configured: true,
        })
        .unwrap(),
        Err(DriverError::Faulted)
    );
    assert_eq!(
        c.request::<EddyProbeStreamEp>(&EddyProbeStream {
            eddy_probe: 0,
            decimate: 1,
        })
        .unwrap(),
        Err(EddyProbeError::Faulted)
    );
    // The way out: reboot into the bootloader.
    let ack = c
        .request::<BootloaderEnterEp>(&BootloaderEnter {
            magic: BOOTLOADER_MAGIC,
        })
        .unwrap()
        .unwrap();
    assert_eq!(ack.kind, BootloaderKind::Simulated);
    let _ = sim.stop();
}
