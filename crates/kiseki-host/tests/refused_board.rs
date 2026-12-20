// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! ksk-qung: a board whose host died with drivers enabled and a heater on
//! must release them at its host-loss timeout even while another host keeps
//! identifying it without adopting it (a bring-up refusing it and retrying
//! every 2 s, a refusal for a schema mismatch, a tool polling identify).
//! Identify and Describe do not restart the device's host-loss timer
//! (`docs/protocol.md` "Host-loss watchdog"). Host <-> simulated device
//! with a thermal plant, in virtual time.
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

fn heater_config() -> HeaterConfig {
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

/// The dead host's session: drivers set up and enabled on every motor, the
/// heater configured and commanded on (deadline 2 s ahead, as the machine
/// sends it). Returns the client (the next host on the same link) and the
/// virtual time of the dead host's last message.
fn dead_host_session() -> (Client<VirtualLink>, SimHandle, std::time::Instant) {
    let clock = World::new(21);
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
    let caps = c.identify().unwrap().caps;
    kiseki_host::tmc2209::setup_all(&mut c, &kiseki_host::tmc2209::Settings::new(0.11, 0.5))
        .unwrap();
    for m in 0..caps.motors {
        assert!(c.enable_motor(m, true).unwrap().enabled);
    }
    c.configure_heater(&heater_config()).unwrap();
    let now = c.request::<GetClock>(&()).unwrap().tick;
    let until = now.wrapping_add(2 * caps.tick_rate_hz);
    c.set_heater(0, u16::MAX, until).unwrap();
    // A request after the topic, so the topic has reached the device.
    c.request::<GetClock>(&()).unwrap();
    let clk = c.clock().clone();
    clk.sleep(Duration::from_millis(50));
    assert!(sim.thermal().lock().unwrap().heater_on[0], "heater on");
    assert!(sim.outputs().enabled.iter().all(|e| *e));
    let last = clk.now() - Duration::from_millis(50);
    (c, sim, last)
}

/// Run `poke` every `every` for `total`, watching the outputs every 10 ms;
/// returns (drivers released at, heater off for good at), from `last`.
fn watch(
    c: &mut Client<VirtualLink>,
    sim: &SimHandle,
    last: std::time::Instant,
    every: Duration,
    total: Duration,
    poke: &mut dyn FnMut(&mut Client<VirtualLink>),
) -> (Duration, Duration) {
    let clk = c.clock().clone();
    let mut released = None;
    let mut heater_off: Option<Duration> = None;
    let mut next = clk.now();
    while clk.elapsed(last) < total {
        if clk.now() >= next {
            poke(c);
            next += every;
        }
        clk.sleep(Duration::from_millis(10));
        let at = clk.elapsed(last);
        if sim.thermal().lock().unwrap().heater_on[0] {
            heater_off = None;
        } else {
            heater_off.get_or_insert(at);
        }
        if sim.outputs().enabled.iter().any(|e| *e) {
            assert!(released.is_none(), "re-enabled after the release");
        } else {
            released.get_or_insert(at);
        }
    }
    (
        released.expect("drivers never released"),
        heater_off.unwrap(),
    )
}

/// The bound: the timeout in force (5 s default) from the dead host's
/// last message, plus the host watch's slot and this test's 10 ms poll.
fn assert_bounds(released: Duration, heater_off: Duration) {
    println!(
        "drivers released {released:?}, heater off {heater_off:?} after the last session message"
    );
    let t = Duration::from_millis(u64::from(HOST_TIMEOUT_DEFAULT_MS));
    assert!(released >= t - Duration::from_millis(20), "{released:?}");
    assert!(released <= t + Duration::from_millis(60), "{released:?}");
    // The heater command lapses at its 2 s deadline, long before.
    assert!(heater_off <= Duration::from_millis(2_100), "{heater_off:?}");
}

/// (a) A bring-up that refuses the board (id, previous id, build hash or
/// link kind) and retries every 2 s for 60 s: identify and describe.
#[test]
fn a_refusing_host_retrying_every_two_seconds_does_not_keep_outputs_on() {
    let (mut c, sim, last) = dead_host_session();
    let (r, h) = watch(
        &mut c,
        &sim,
        last,
        Duration::from_secs(2),
        Duration::from_secs(60),
        &mut |c| {
            c.identify().unwrap();
        },
    );
    assert_bounds(r, h);
}

/// (b) A host whose schema differs stops after the stable identify (the only
/// request whose encoding every version shares; `Client::identify` returns
/// `SchemaMismatch` before sending `Describe`).
#[test]
fn a_schema_mismatching_host_retrying_does_not_keep_outputs_on() {
    let (mut c, sim, last) = dead_host_session();
    let (r, h) = watch(
        &mut c,
        &sim,
        last,
        Duration::from_secs(2),
        Duration::from_secs(60),
        &mut |c| {
            c.identify_stable().unwrap();
        },
    );
    assert_bounds(r, h);
}

/// (c) A tool polling identify ten times a second.
#[test]
fn an_identify_poll_loop_does_not_keep_outputs_on() {
    let (mut c, sim, last) = dead_host_session();
    let (r, h) = watch(
        &mut c,
        &sim,
        last,
        Duration::from_millis(100),
        Duration::from_secs(20),
        &mut |c| {
            c.identify_stable().unwrap();
        },
    );
    assert_bounds(r, h);
}

/// (d) After such a refusal the next accepted session finds the board
/// released with `HostLost` latched (the timeout's own fault, detail =
/// timeout in ms), clears it and works normally; (e) its own traffic keeps
/// the board alive past the timeout as before.
#[test]
fn an_accepted_session_after_a_refusal_sees_host_lost_and_works() {
    let (mut c, sim, last) = dead_host_session();
    watch(
        &mut c,
        &sim,
        last,
        Duration::from_secs(2),
        Duration::from_secs(10),
        &mut |c| {
            c.identify().unwrap();
        },
    );
    let caps = c.identify().unwrap().caps;
    let f = c.clear_fault().unwrap().expect("HostLost latched");
    assert_eq!(
        (f.code, f.severity, f.detail),
        (
            FaultCode::HostLost,
            Severity::Shutdown,
            HOST_TIMEOUT_DEFAULT_MS
        )
    );
    c.drain_events();
    for m in 0..caps.motors {
        assert!(c.enable_motor(m, true).unwrap().enabled);
    }
    let clk = c.clock().clone();
    let t0 = clk.now();
    while clk.elapsed(t0) < Duration::from_secs(15) {
        c.request::<kiseki_proto::HostAliveEp>(&()).unwrap();
        clk.sleep(Duration::from_millis(100));
    }
    assert!(sim.outputs().enabled.iter().all(|e| *e));
    assert_eq!(c.clear_fault().unwrap(), None);
}

/// ksk-ah7s: a debug tool polling every read the device has, ten times a
/// second for 60 s (identify, describe, the chip id, the plain clock exchange,
/// position, stop groups, inputs, driver info and a register read, the
/// host-timeout query, system info, timing, thermal info, probe stats,
/// LED info, link counters): none of them restarts the timer (`docs/protocol.md` "Host
/// liveness"), so the dead host's drivers release at its timeout and the
/// heater command lapses at its deadline.
#[test]
fn a_debug_tool_polling_every_read_does_not_keep_outputs_on() {
    let (mut c, sim, last) = dead_host_session();
    let (r, h) = watch(
        &mut c,
        &sim,
        last,
        Duration::from_millis(100),
        Duration::from_secs(60),
        &mut |c| {
            // The table pins which keys are reads; poll each of them.
            for e in ENDPOINTS.iter().filter(|e| e.liveness == Liveness::Never) {
                let id = e.id;
                if id == Identify::REQ_ID {
                    c.send_request::<Identify>(&()).unwrap();
                } else if id == Describe::REQ_ID {
                    c.send_request::<Describe>(&()).unwrap();
                } else if id == ChipIdEp::REQ_ID {
                    c.send_request::<ChipIdEp>(&()).unwrap();
                } else if id == GetClock::REQ_ID {
                    // Also what a non-session client's sample sends.
                    c.clock_sample().unwrap();
                } else if id == Position::REQ_ID {
                    c.send_request::<Position>(&GetPosition { motor: 0 })
                        .unwrap();
                } else if id == GroupListEp::REQ_ID {
                    c.send_request::<GroupListEp>(&()).unwrap();
                } else if id == InputReadEp::REQ_ID {
                    c.send_request::<InputReadEp>(&()).unwrap();
                } else if id == DriverInfoEp::REQ_ID {
                    c.send_request::<DriverInfoEp>(&0).unwrap();
                } else if id == SystemInfoEp::REQ_ID {
                    c.send_request::<SystemInfoEp>(&()).unwrap();
                } else if id == TimingEp::REQ_ID {
                    c.send_request::<TimingEp>(&TimingReq {
                        page: 0,
                        reset: false,
                    })
                    .unwrap();
                } else if id == ThermalInfoEp::REQ_ID {
                    c.send_request::<ThermalInfoEp>(&()).unwrap();
                } else if id == EddyProbeStatsEp::REQ_ID {
                    c.send_request::<EddyProbeStatsEp>(&0).unwrap();
                } else if id == LedInfoEp::REQ_ID {
                    c.send_request::<LedInfoEp>(&()).unwrap();
                } else if id == MotorGroupGetEp::REQ_ID {
                    c.send_request::<MotorGroupGetEp>(&()).unwrap();
                } else if id == LinkStatsEp::REQ_ID {
                    c.send_request::<LinkStatsEp>(&()).unwrap();
                } else {
                    panic!("read endpoint {} not polled", e.path);
                }
            }
            // The read forms of the read-or-write endpoints.
            c.send_request::<DriverRegEp>(&DriverReg {
                motor: 0,
                reg: 0x6f,
                write: None,
            })
            .unwrap();
            c.send_request::<HostTimeoutEp>(&None).unwrap();
            c.pump(Duration::from_millis(5)).unwrap();
            c.drain_events();
        },
    );
    assert_bounds(r, h);
}
