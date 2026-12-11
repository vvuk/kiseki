// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Device thermal safety end to end at the protocol level: host client <->
//! simulated device with a thermal plant, in virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_host::{Client, World};
use kiseki_link::vlink::{VirtualLink, link_pair};
use kiseki_proto::*;
use kiseki_sim::{SimChannelSpec, SimConfig, SimHandle, SimThermalSpec, spawn_virtual};
use kiseki_thermal::plant::PlantParams;
use kiseki_thermal::sensor::{Curve, Divider};
use std::time::Duration;

fn divider() -> Divider {
    Divider {
        curve: Curve::builtin("epcos-b57560g104f").unwrap(),
        pullup: 4700.0,
        series: 0.0,
        bits: 12,
        oversample: 16,
    }
}

fn setup() -> (Client<VirtualLink>, SimHandle) {
    let clock = World::new(3);
    let (h, d) = link_pair(&clock, 255, 9);
    let cfg = SimConfig {
        thermal: SimThermalSpec {
            plants: vec![PlantParams::hotend()],
            channels: vec![SimChannelSpec {
                divider: divider(),
                plant: Some(0),
            }],
            heaters: vec![Some(0)],
            pwm_outputs: vec![vec![0]],
            noise_codes: 1.0,
            seed: 5,
        },
        ..SimConfig::default()
    };
    let sim = spawn_virtual(d, cfg);
    let mut c = Client::new(h);
    c.identify().unwrap();
    (c, sim)
}

/// Limits for 0..280 °C as the machine computes them.
fn config() -> HeaterConfig {
    let d = divider();
    let r = |t: f64| d.raw(t).round() as u16;
    HeaterConfig {
        heater: 0,
        channel: 0,
        rising: false,
        raw_min: r(285.0 + 40.0),
        raw_max: r(-10.0),
        raw_hot: r(285.0),
        max_duty: u16::MAX,
        pwm_period_ms: 100,
        max_jump: (d.max_slope(0.0, 285.0) * 20.0).round() as u16,
        stuck_reports: 240,
        runaway: RunawayRule {
            min_duty: 58_000,
            window_ms: 30_000,
            min_rise: (d.min_slope(0.0, 285.0) * 2.0).ceil().max(16.0) as u16,
        },
    }
}

/// Bang-bang around `target` for `secs`; returns (max temperature seen
/// by the host, faults).
fn heat(c: &mut Client<VirtualLink>, target: f64, secs: f64) -> (f64, Vec<Fault>) {
    let d = divider();
    let clk = c.clock().clone();
    let t0 = clk.now();
    let mut max: f64 = 0.0;
    let mut faults = Vec::new();
    let mut on = true;
    while clk.elapsed(t0).as_secs_f64() < secs {
        c.pump(Duration::from_millis(50)).unwrap();
        for e in c.drain_events() {
            if let kiseki_host::Event::Fault(f) = e {
                faults.push(f);
            }
        }
        if faults.iter().any(|f| f.severity > Severity::Warning) {
            // Keep running a little so a test sees the outputs settle.
            clk.sleep(Duration::from_millis(100));
            break;
        }
        for r in c.take_thermal() {
            let t = d.temperature(f64::from(r.raw[0]));
            max = max.max(t);
            if t > target + 1.0 {
                on = false;
            } else if t < target - 1.0 {
                on = true;
            }
            // Deadline 2 s after the measurement, on the device's clock.
            let until = r.tick.wrapping_add(2 * 10_000_000);
            c.set_heater(0, if on { u16::MAX } else { 0 }, until)
                .unwrap();
        }
    }
    (max, faults)
}

#[test]
fn heats_holds_and_trips_on_a_detached_sensor() {
    let (mut c, sim) = setup();
    let info = c.thermal_info().unwrap();
    assert_eq!(
        (info.adc_channels, info.heaters, info.pwm_outputs),
        (1, 1, 1)
    );
    // Refused before configuration.
    let (max, _) = heat(&mut c, 200.0, 5.0);
    assert!(max < 30.0, "{max}");
    c.configure_heater(&config()).unwrap();
    let (max, faults) = heat(&mut c, 200.0, 150.0);
    let truth = sim.thermal().lock().unwrap().heater_temp(0).unwrap();
    println!("held 200 °C: host max {max:.1}, plant sensor {truth:.1} °C");
    assert!(faults.iter().all(|f| f.severity == Severity::Warning));
    assert!((truth - 200.0).abs() < 6.0);
    // The sensor falls off the block: the host keeps commanding (it sees a
    // cold sensor), the device's runaway rule stops it.
    sim.thermal().lock().unwrap().plants[0].detached = true;
    let clk = c.clock().clone();
    let t0 = clk.now();
    let (_, faults) = heat(&mut c, 200.0, 40.0);
    let f = faults
        .iter()
        .find(|f| f.code == FaultCode::HeatingStalled)
        .expect("runaway fault");
    let th = sim.thermal();
    let g = th.lock().unwrap();
    println!(
        "detached: HeatingStalled after {:.1} s, block {:.0} °C",
        clk.elapsed(t0).as_secs_f64(),
        g.plants[0].block
    );
    assert_eq!(f.source, FaultSource::Heater(0));
    assert!(!g.heater_on[0]);
}

/// A new session on a device that kept the previous session's heater
/// configuration (no reset) configures looser limits: the device takes
/// them in place of the old ones while the heater is off, and refuses
/// them while it is on (K-628).
#[test]
fn a_new_session_configures_looser_limits_without_a_reset() {
    let (mut c, sim) = setup();
    c.configure_heater(&config()).unwrap();
    heat(&mut c, 120.0, 20.0);
    let d = divider();
    let mut looser = config();
    looser.raw_max = d.raw(-20.0).round() as u16; // colder min-temp
    // On: refused, with a message that says why.
    let now = c.request::<GetClock>(&()).unwrap().tick;
    c.set_heater(0, u16::MAX, now.wrapping_add(10_000_000))
        .unwrap();
    c.pump(Duration::from_millis(20)).unwrap();
    assert!(sim.thermal().lock().unwrap().heater_on.iter().any(|on| *on));
    let e = c.configure_heater(&looser).unwrap_err().to_string();
    assert!(e.contains("loosens a limit while the heater is on"), "{e}");
    // The session ends (port closed): heater off and disarmed, the
    // configuration kept.
    sim.host_disconnect();
    c.clock().sleep(Duration::from_millis(100));
    assert!(!sim.thermal().lock().unwrap().heater_on[0]);
    // The next session: identify, clear the host-loss fault, configure.
    c.identify().unwrap();
    c.pump(Duration::from_millis(20)).unwrap();
    c.drain_events();
    c.clear_fault().unwrap();
    assert_eq!(c.thermal_info().unwrap().configured & 1, 1);
    c.configure_heater(&looser).unwrap();
    let before = sim.thermal().lock().unwrap().heater_temp(0).unwrap();
    let (max, faults) = heat(&mut c, 140.0, 20.0);
    assert!(
        faults.iter().all(|f| f.severity == Severity::Warning),
        "{faults:?}"
    );
    assert!(max > before + 10.0, "{before} -> {max}");
}

#[test]
fn host_silence_turns_the_heater_off_at_the_deadline() {
    let (mut c, sim) = setup();
    c.configure_heater(&config()).unwrap();
    heat(&mut c, 150.0, 60.0);
    let clk = c.clock().clone();
    // Host stops: last command's deadline is <= 2 s after its report.
    let t0 = clk.now();
    let mut off_at = None;
    while clk.elapsed(t0) < Duration::from_secs(4) {
        clk.sleep(Duration::from_millis(10));
        let on = sim.thermal().lock().unwrap().heater_on[0];
        if on {
            off_at = None;
        } else {
            off_at.get_or_insert(clk.elapsed(t0));
        }
    }
    let secs = clk.elapsed(t0).as_secs_f64();
    let off = off_at.unwrap();
    // Off for good well before the 5 s host-loss timeout.
    assert!(off < Duration::from_millis(2_300), "{off:?} of {secs}");
    assert!(!sim.thermal().lock().unwrap().heater_on[0]);
}

#[test]
fn open_and_shorted_sensor_and_stuck_heater() {
    for fault in [
        kiseki_sim::ChannelFault::Open,
        kiseki_sim::ChannelFault::Short,
    ] {
        let (mut c, sim) = setup();
        c.configure_heater(&config()).unwrap();
        heat(&mut c, 100.0, 30.0);
        sim.thermal().lock().unwrap().channel_fault[0] = Some(fault);
        let (_, faults) = heat(&mut c, 100.0, 1.0);
        let f = faults
            .iter()
            .find(|f| f.severity > Severity::Warning)
            .unwrap();
        // Range, or the jump into it when the fault fell mid-report.
        assert!(
            matches!(f.code, FaultCode::SensorRange | FaultCode::SensorJump),
            "{fault:?}: {faults:?}"
        );
        assert!(!sim.thermal().lock().unwrap().heater_on[0]);
    }
    // MOSFET shorted: the device cannot switch it off; it reaches the hot
    // limit, faults OverTemp and calls the power cut-off hook (the sim
    // models a bound PS-ON relay: heating stops).
    let (mut c, sim) = setup();
    c.configure_heater(&config()).unwrap();
    sim.thermal().lock().unwrap().stuck_on[0] = true;
    let (_, faults) = heat(&mut c, 0.0, 200.0);
    let f = faults
        .iter()
        .find(|f| f.code == FaultCode::OverTemp)
        .unwrap();
    let th = sim.thermal();
    let g = th.lock().unwrap();
    println!(
        "stuck-on heater: OverTemp at raw {}, block now {:.0} °C, cut-offs {}",
        f.detail, g.plants[0].block, g.cutoffs
    );
    assert!(g.power_cut);
    assert!(g.plants[0].block < 300.0);
}
