// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Z homing with the sensor-only device of the STM32F042 image as the
//! probe (Cartographer V3) and the motors on the mainboard: the trigger
//! reaches Z through the host relay, and everything that can go wrong with
//! the probe's device must stop Z above the bed. The device is the image's
//! own logic (`kiseki-host/tests/support/sensor_device.rs`), its coil the
//! simulated printer's.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(clippy::indexing_slicing)]

use crate::common::*;
use kiseki_config::Axis;
use kiseki_host::can_discovery::{DiscoveryOptions, bring_up as discover};
use kiseki_link::can_discovery::node_ids;
use kiseki_link::canlink::CanLink;
use kiseki_link::membus::MemCanBus;
use kiseki_link::vlink::link_pair;
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::*;
use std::time::Duration;

#[path = "../../../kiseki-host/tests/support/sensor_device.rs"]
#[allow(dead_code)]
mod sensor_device;
use sensor_device::{Env, Shared, device, start, start_can, state};

const BED_Z: f64 = 0.37;
const HOME_TOL: f64 = 0.010;
/// Z's homing speed in the config, mm/s.
const SPEED: f64 = 5.0;
/// The motor device's own stop without keepalives
/// (`kiseki_host::trigger::Keepalive::default`), ms.
const KEEPALIVE_MS: f64 = 50.0;

/// The Ender 3 fixture with a Cartographer V3 as its probe. `bus` is the
/// `i2c-bus` node's body: empty for the board's default.
fn config(name: &str, link: &str, bus: &str) -> kiseki_config::PrinterConfig {
    let t =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    let new = t
        .replace(
            "eddy-probe \"eddy\" bus=\"probe\" {",
            &format!(
                "device \"carto\" board=\"cartographer-v3\" {{\n    {link}\n}}\ni2c-bus \"ldc\" from=\"carto:LDC-I2C-BUS\" {{\n{bus}}}\neddy-probe \"eddy\" from=\"carto:LDC\" bus=\"ldc\" {{"
            ),
        )
        .replace(
            "    reference-clock \"external\" hz=12_000_000\n",
            "    reference-clock \"external\" hz=24_000_000\n",
        );
    assert_ne!(new, t);
    let cfg = config_text(&format!("sensor-only-{name}"), &new);
    let p = cfg.eddy_probe.as_ref().unwrap();
    assert_eq!(cfg.devices[p.device].name, "carto");
    assert!(
        cfg.steppers
            .iter()
            .filter(|s| role_moves(s.drives, Axis::Z))
            .all(|s| s.motor.device != p.device)
    );
    cfg
}

struct Rig {
    m: Machine,
    sim: SimPrinter,
    env: Shared,
}

/// The simulated device `i` taken out, and the image's on a link of its own
/// in its place.
fn replace(
    cfg: &kiseki_config::PrinterConfig,
    i: usize,
    sim: &SimPrinter,
    links: &mut [MachineLink],
    prepare: fn(&mut sensor_device::Device),
) -> Shared {
    let clock = sim.clock().clone();
    let can = cfg.devices[i].link.kind == kiseki_config::LinkClass::Can;
    let mut dev = device(can, "carto", cfg.expected_build(i).hash);
    prepare(&mut dev);
    if can {
        let bus = MemCanBus::new(&clock, 13);
        bus.set_latency(Duration::from_micros(300), Duration::from_micros(100));
        let env = start_can(&clock, &bus, dev, "carto");
        let (scan, mut found) = discover(
            &mut bus.endpoint(),
            &clock,
            &DiscoveryOptions::default(),
            false,
            |n| {
                let (tx, rx) = node_ids(n);
                Ok(CanLink::with_clock(bus.endpoint(), tx, rx, clock.clone()))
            },
        )
        .unwrap();
        assert_eq!(found.len(), 1, "{scan:?}");
        links[i] = MachineLink::MemCan(found.remove(0).1);
        env
    } else {
        let (host, d) = link_pair(&clock, 255, 5);
        host.delay_handle().set(Duration::from_micros(300));
        d.delay_handle().set(Duration::from_micros(800));
        links[i] = MachineLink::Virtual(host);
        start(&clock, d, dev, &state())
    }
}

/// The simulated printer, Z `above` the bed, with its probe device taken
/// out and `dev` on a link of its own in its place.
fn spawn(
    cfg: &kiseki_config::PrinterConfig,
    above: f64,
    prepare: fn(&mut sensor_device::Device),
) -> (SimPrinter, Vec<MachineLink>, Shared) {
    let i = cfg.eddy_probe.as_ref().unwrap().device;
    let mut so = sim_opts([30.0, 25.0, BED_Z + above]);
    so.bed_z = BED_Z;
    so.drift_ppm = vec![150.0];
    let (sim, mut links) = SimPrinter::spawn(cfg, &so).unwrap();
    let env = replace(cfg, i, &sim, &mut links, prepare);
    {
        let probe = sim.eddy_probe().unwrap();
        let g = probe.lock().unwrap();
        let (spec, height) = (g.spec, g.height.clone().unwrap());
        env.lock().unwrap().coil = Some(std::sync::Arc::new(move || {
            let h = height();
            (spec.freq(h), h > spec.ahe_above_mm)
        }));
    }
    (sim, links, env)
}

/// A printer that has homed X and Y.
fn rig(cfg: &kiseki_config::PrinterConfig, above: f64) -> Rig {
    let (sim, links, env) = spawn(cfg, above, |_| ());
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    assert_eq!(m.state(), State::Ready);
    m.home(&[Axis::X, Axis::Y]).unwrap();
    Rig { m, sim, env }
}

impl Rig {
    fn height(&self) -> f64 {
        self.sim.toolhead()[2] - BED_Z
    }

    fn end(self) {
        drop(self.m);
        self.sim.stop();
    }
}

/// Homes Z from the far range; the stop latency, ms.
fn homes(cfg: &kiseki_config::PrinterConfig, khz: u16, pull_ups: bool) -> f64 {
    // 15 mm after the hop.
    let r = rig(cfg, 10.0);
    let mode = r.env.lock().unwrap().bus_mode.unwrap();
    assert_eq!((mode.khz, mode.internal_pull_ups), (khz, pull_ups));
    let rep = r.m.home(&[Axis::Z]).unwrap();
    let a = &rep[0].approaches[0];
    let lat = a.stop_latency.unwrap() * 1e3;
    let err = r.m.position().toolhead[2].unwrap() - r.height();
    println!(
        "{khz} kHz: stop latency {lat:.2} ms, overshoot {:.4} mm, Z error {:.2} um",
        a.overshoot,
        err * 1e3
    );
    assert!(err.abs() < HOME_TOL, "{err}");
    assert!(r.sim.min_nozzle_gap() > 1.0, "{}", r.sim.min_nozzle_gap());
    let e = r.env.lock().unwrap();
    assert!(e.trips > 0);
    // The trip's tick is that of the conversion that passed the threshold,
    // late by the three register reads before the stamp and by where the
    // conversion ended in the poll.
    let late = if khz == 400 {
        -200.0..=1000.0
    } else {
        900.0..=1600.0
    };
    assert!(!e.trip_delays.is_empty());
    assert!(
        e.trip_delays.iter().all(|d| late.contains(d)),
        "{:?}",
        e.trip_delays
    );
    drop(e);
    assert_eq!(r.m.state(), State::Ready);
    r.end();
    lat
}

const USB: &str = "link \"usb\" id=\"carto\"";
const CAN: &str = "link \"can\" id=\"carto\" interface=\"can0\"";

#[test]
fn homes_z_on_usb_at_the_boards_100_khz() {
    let lat = homes(&config("usb", USB, ""), 100, true);
    assert!(lat < 5.0, "{lat}");
}

#[test]
fn homes_z_on_can_at_the_boards_100_khz() {
    let lat = homes(&config("can", CAN, ""), 100, true);
    assert!(lat < 6.0, "{lat}");
}

#[test]
fn homes_z_at_400_khz() {
    let fast = "    speed-khz 400\n    internal-pull-ups #false\n";
    let lat = homes(&config("fast", USB, fast), 400, false);
    assert!(lat < 5.0, "{lat}");
}

/// The far move toward the bed, `harm` done to the probe's device at 5 mm:
/// the error, and how far Z went on from there, mm.
fn harmed(name: &str, link: &str, harm: fn(&mut Env)) -> (MachineError, f64) {
    let r = rig(&config(name, link, ""), 15.0);
    let (res, at) = std::thread::scope(|s| {
        let h =
            r.m.clock()
                .spawn_scoped(s, "op", || r.m.home(&[Axis::Z]))
                .unwrap();
        let mut at = f64::NAN;
        for _ in 0..60_000 {
            if r.height() < 5.0 {
                at = r.height();
                harm(&mut r.env.lock().unwrap());
                break;
            }
            r.m.clock().sleep(Duration::from_millis(1));
        }
        (h.join().unwrap(), at)
    });
    let e = res.unwrap_err();
    // It stays stopped.
    let stop = r.height();
    r.m.clock().sleep(Duration::from_secs(1));
    assert!((r.height() - stop).abs() < 1e-9 || r.height() > stop);
    println!("{name}: harmed at {at:.3} mm, stopped at {stop:.3} mm: {e}");
    assert!(!r.m.homed()[2]);
    assert_ne!(r.m.state(), State::Ready);
    assert_eq!(r.env.lock().unwrap().trips, 0, "a fault, not a trigger");
    r.end();
    (e, at - stop)
}

/// Longest way on, mm, for a stop `ms` after the harm, with 2 ms for the
/// test's own steps and the deceleration.
fn way(ms: f64) -> f64 {
    SPEED * (ms + 2.0) * 1e-3 + 0.01
}

/// The chip stops converting: the device's stale bound (26 ms), then the
/// relay.
#[test]
fn a_chip_that_goes_stale_stops_z() {
    for (name, link) in [("stale-usb", USB), ("stale-can", CAN)] {
        let (e, on) = harmed(name, link, |e| e.converting = false);
        assert!(on < way(26.0 + 10.0), "{on}");
        assert!(e.to_string().contains("EddyProbeStale"), "{e}");
    }
}

/// The bus fails: the transfer's timeout, then the relay.
#[test]
fn a_failing_bus_stops_z() {
    for (name, link) in [("bus-usb", USB), ("bus-can", CAN)] {
        let (e, on) = harmed(name, link, |e| e.fail = true);
        assert!(on < way(15.0), "{on}");
        assert!(e.to_string().contains("EddyProbeError"), "{e}");
    }
}

/// The device hangs or loses its power: nothing arrives any more, and the
/// mainboard stops Z when the keepalives do not come.
#[test]
fn a_silent_device_stops_z_by_the_keepalive() {
    for (name, link) in [("silent-usb", USB), ("silent-can", CAN)] {
        let (e, on) = harmed(name, link, |e| e.running = false);
        assert!(e.to_string().contains("KeepaliveLost"), "{e}");
        assert!(on < way(KEEPALIVE_MS), "{on}");
    }
}

/// Its cable is pulled.
#[test]
fn an_unplugged_device_stops_z() {
    let (_, on) = harmed("unplugged", USB, |e| e.plugged = false);
    assert!(on < way(KEEPALIVE_MS), "{on}");
}

/// A failed crystal check: the printer does not start, says why, and the
/// clean-up of the failed start finds nothing wrong with the device.
#[test]
fn a_failed_crystal_check_refuses_the_start() {
    use kiseki_proto::{Fault, FaultCode, FaultSource, Severity, boot_check};
    for (name, link) in [("crystal-usb", USB), ("crystal-can", CAN)] {
        let cfg = config(name, link, "");
        let (sim, links, _env) = spawn(&cfg, 15.0, |d| {
            d.lock_out(Fault {
                source: FaultSource::System,
                code: FaultCode::BootCheck,
                severity: Severity::Shutdown,
                tick: 0,
                detail: boot_check::detail(boot_check::CRYSTAL_AFTER, 9_000),
            });
        });
        let e = Machine::start(cfg, links, MachineOptions::default()).unwrap_err();
        println!("{name}: {e}");
        assert!(matches!(e, MachineError::LockedOut { .. }), "{e:?}");
        assert!(e.to_string().contains("device `carto`"), "{e}");
        assert!(e.to_string().contains("crystal"), "{e}");
        sim.stop();
    }
}

/// The input shaper measurement with the image's accelerometer: a CoreXY
/// whose toolhead has the Cartographer as well, its ADXL345 on the simulated
/// frame's true motion.
fn measures(name: &str, link: &str, rate: u32, axis: Axis, f: f64, z: f64) {
    use kiseki_machine::sim::plant::SimPlantSpec;
    use kiseki_sim::accel::{G_MM_S2, SimAccelSpec};
    let file = |n: &str| std::fs::read_to_string(root().join("configs/sim").join(n)).unwrap();
    let base = file("corexy-4z-ebb36.kdl").replace("format-version 1\n", "");
    let new = file("corexy-accel-ebb36.kdl")
        .replace(
            "include \"corexy-4z-ebb36.kdl\"",
            &format!("{base}\ndevice \"carto\" board=\"cartographer-v3\" {{\n    {link}\n}}\n"),
        )
        .replace("tool:SPI2-BUS", "carto:ACCEL-SPI-BUS")
        .replace("tool:ADXL345", "carto:ADXL345")
        .replace("sample-rate 1600", &format!("sample-rate {rate}"));
    let cfg = config_text(&format!("sensor-only-shaper-{name}"), &new);
    let i = cfg.devices.iter().position(|d| d.name == "carto").unwrap();
    let mut so = sim_opts([150.0, 150.0, 20.0]);
    so.plant = Some(SimPlantSpec::default());
    so.accel_spec = Some(SimAccelSpec::default());
    let (sim, mut links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let env = replace(&cfg, i, &sim, &mut links, |_| ());
    let clock = sim.clock().clone();
    let source = sim.accel().unwrap().lock().unwrap().source.clone().unwrap();
    let zero = clock.now() - Duration::from_nanos(clock.world().unwrap().now_ns());
    let per_s = f64::from(sensor_device::HZ);
    let world = clock.world().unwrap().clone();
    env.lock().unwrap().adxl.signal = std::sync::Arc::new(move |tick| {
        // The tick's time, from its distance to now. The frame's motion is
        // known up to now only and a pass looks ahead by its own length, so
        // the chip sees all of it 5 ms late.
        let now = world.now_ns();
        let here = sensor_device::TICK0.wrapping_add((now * 48 / 1000) as u32);
        let ahead = f64::from(tick.wrapping_sub(here) as i32) / per_s;
        let at = now as f64 / 1e9 + ahead - 0.005;
        let v = |s: f64| {
            source
                .velocity(zero + Duration::from_secs_f64(s.max(0.0)))
                .unwrap_or_default()
        };
        let dt = 1.0 / f64::from(rate);
        let (a, b) = (v(at - dt), v(at));
        // 3.9 mg a count.
        [0, 1, 2].map(|k| {
            let g = (b[k] - a[k]) / dt / G_MM_S2 + f64::from(u8::from(k == 2));
            (g / 0.0039).round() as i16
        })
    });
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    m.move_to([Some(150.0), Some(150.0), None], 100.0).unwrap();
    let q = MeasureRequest {
        axis: Some(axis),
        f_min: Some(f - 20.0),
        f_max: Some(f + 20.0),
        ..MeasureRequest::default()
    };
    let res = m.resonance_measure(&q, &mut |_| {}).unwrap();
    let mode = res.result.modes[0];
    println!(
        "{name} {axis:?}: {:.2} Hz, {:.3}",
        mode.frequency, mode.damping
    );
    assert!((mode.frequency / f - 1.0).abs() < 0.02, "{mode:?}");
    assert!((mode.damping - z).abs() < 0.03, "{mode:?}");
    let e = env.lock().unwrap();
    assert_eq!(e.adxl.lost, 0);
    assert!(
        e.adxl.read > 10_000 && !e.adxl.measuring(),
        "{}",
        e.adxl.read
    );
}

#[test]
fn measures_the_input_shaper_on_can() {
    measures("can", CAN, 1600, Axis::X, 48.0, 0.08);
}

#[test]
fn measures_the_input_shaper_on_usb_at_the_full_rate() {
    measures("usb", USB, 3200, Axis::Y, 37.0, 0.12);
}
