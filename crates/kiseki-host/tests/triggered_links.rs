// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Triggered stops through the relay hub over real link types: each
//! simulated device sits behind a pty running the serial stream framing
//! (as a USB CDC-ACM device does), or on SocketCAN (`vcan`, opt-in: ignored
//! by default, run with `--run-ignored only` after creating the interface). Sensor on one link, motors on another, as on a printer with
//! a CAN toolhead and a USB mainboard.
// Real-time test (see docs/development.md, "Time in tests"): real ptys and
// threads. The default suite keeps the clean trigger and the tests of real
// link behaviour (stalled and dying links, timestamp placement); the rest
// are ignored variants of virtual-time tests.
#![allow(clippy::disallowed_methods)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_host::motion::{decel_to_rest, segment_from_poly};
use kiseki_host::relay::{Hub, HubLink};
use kiseki_host::trigger::{
    Device, MotorMove, Outcome, TriggerSource, TriggeredMove, TriggeredReport, run,
};
use kiseki_host::{Client, HostError};
use kiseki_link::serial::SerialLink;
use kiseki_link::{BlockingLink, Link, LinkTx, SplitLink};
use kiseki_motion_eval::FRAC_BITS;
use kiseki_proto::*;
use kiseki_sim::{InputSource, SimConfig, SimHandle, spawn};
use serialport::SerialPort as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// One at a time (timing is part of what is checked; see `triggered.rs`).
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

const TIME_SCALE: f64 = 0.25;
const V: f64 = 1.0;

/// Device side of a link that can stop reading (a wedged device: the host's
/// writes then fill the kernel buffer and block).
struct Stall<L> {
    inner: L,
    stalled: Arc<AtomicBool>,
}

impl<L: Link> Link for Stall<L> {
    type Error = L::Error;
    fn mtu(&self) -> usize {
        self.inner.mtu()
    }
    fn send(&mut self, m: &[u8]) -> Result<(), L::Error> {
        self.inner.send(m)
    }
    fn try_recv(&mut self, b: &mut [u8]) -> Result<Option<usize>, L::Error> {
        if self.stalled.load(Ordering::Relaxed) {
            return Ok(None);
        }
        self.inner.try_recv(b)
    }
}

impl<L: BlockingLink> BlockingLink for Stall<L> {
    fn recv_timeout(&mut self, b: &mut [u8], t: Duration) -> Result<Option<usize>, L::Error> {
        if self.stalled.load(Ordering::Relaxed) {
            std::thread::sleep(t);
            return Ok(None);
        }
        self.inner.recv_timeout(b, t)
    }
}

/// Host-side send stall, armed by the test: the first `motion/start`
/// sent after arming blocks `first` and is lost; every send until
/// `until` (from that moment) blocks until then and is lost (a link whose
/// device stopped taking data, as the host sees it).
#[derive(Default)]
struct SendStall {
    armed: AtomicBool,
    plan: std::sync::Mutex<Option<(Duration, Duration)>>,
    since: std::sync::Mutex<Option<Instant>>,
}

impl SendStall {
    fn arm(&self, first: Duration, until: Duration) {
        *self.plan.lock().unwrap() = Some((first, until));
        self.armed.store(true, Ordering::Relaxed);
    }
    fn since(&self) -> Option<Instant> {
        *self.since.lock().unwrap()
    }
    /// Whether to swallow `msg` (after blocking).
    fn stall(&self, msg: &[u8]) -> bool {
        let plan = *self.plan.lock().unwrap();
        let Some((first, until)) = plan else {
            return false;
        };
        let mut since = self.since.lock().unwrap();
        if since.is_none()
            && self.armed.load(Ordering::Relaxed)
            && split(msg).is_ok_and(|(h, _)| h.key == StartStream::REQ_ID)
        {
            *since = Some(Instant::now());
            drop(since);
            std::thread::sleep(first);
            return true;
        }
        if let Some(t0) = *since {
            drop(since);
            let end = t0 + until;
            let now = Instant::now();
            if now < end {
                std::thread::sleep(end - now);
                return true;
            }
        }
        false
    }
}

/// Host side of a link that drops the next `n` `group/stop` messages and
/// can stall its sends ([`SendStall`]).
struct DropStops<L> {
    inner: L,
    n: Arc<AtomicU32>,
    stall: Arc<SendStall>,
}
struct DropStopsTx<T> {
    inner: T,
    n: Arc<AtomicU32>,
    stall: Arc<SendStall>,
}
impl<T: LinkTx> LinkTx for DropStopsTx<T> {
    type Error = T::Error;
    fn send(&mut self, msg: &[u8]) -> Result<(), T::Error> {
        if self.stall.stall(msg) {
            return Ok(());
        }
        if let Ok((h, _)) = split(msg)
            && h.key == GroupStopTopic::TOPIC_ID
        {
            let n = self.n.load(Ordering::Relaxed);
            if n > 0 {
                self.n.store(n - 1, Ordering::Relaxed);
                return Ok(());
            }
        }
        self.inner.send(msg)
    }
}
impl<L: Link> Link for DropStops<L> {
    type Error = L::Error;
    fn mtu(&self) -> usize {
        self.inner.mtu()
    }
    fn send(&mut self, m: &[u8]) -> Result<(), L::Error> {
        self.inner.send(m)
    }
    fn try_recv(&mut self, b: &mut [u8]) -> Result<Option<usize>, L::Error> {
        self.inner.try_recv(b)
    }
}
impl<L: BlockingLink> BlockingLink for DropStops<L> {
    fn recv_timeout(&mut self, b: &mut [u8], t: Duration) -> Result<Option<usize>, L::Error> {
        self.inner.recv_timeout(b, t)
    }
}
impl<L: SplitLink> SplitLink for DropStops<L> {
    type Tx = DropStopsTx<L::Tx>;
    type Rx = L::Rx;
    fn split(self) -> (Self::Tx, L::Rx) {
        let (tx, rx) = self.inner.split();
        (
            DropStopsTx {
                inner: tx,
                n: self.n,
                stall: self.stall,
            },
            rx,
        )
    }
}

/// How a device is reached.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// pty with the serial stream framing.
    Pty,
    /// SocketCAN interface from `KISEKI_VCAN` (default `vcan0`).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Vcan,
}

struct Dev {
    sim: Option<SimHandle>,
    stalled: Arc<AtomicBool>,
    /// Host-side send stall of this device's link.
    send_stall: Arc<SendStall>,
    /// Extra non-blocking writer on the pty slave, to fill the device's
    /// input buffer (pty devices).
    filler: Option<std::fs::File>,
    /// Keeps the pty slave open until the host has opened it.
    _slave: Option<serialport::TTYPort>,
}

struct Rig {
    devs: Vec<Device<HubLink>>,
    sim: Vec<Dev>,
    hub: Hub,
    drop_stops: Arc<AtomicU32>,
}

impl Rig {
    fn sim(&self, i: usize) -> &SimHandle {
        self.sim[i].sim.as_ref().unwrap()
    }
}

fn cfg(i: usize, drift: f64) -> SimConfig {
    SimConfig {
        drift_ppm: drift,
        time_scale: TIME_SCALE,
        initial_tick: 0xC000_0000u32.wrapping_add(0x1357_9bdf * i as u32),
        ..SimConfig::default()
    }
}

/// Streams need enabled drivers.
fn enabled(mut d: Device<HubLink>) -> Device<HubLink> {
    kiseki_host::tmc2209::setup_all(
        &mut d.client,
        &kiseki_host::tmc2209::Settings::new(0.11, 0.5),
    )
    .unwrap();
    for m in 0..d.info.caps.motors {
        d.client.enable_motor(m, true).unwrap();
    }
    for i in 0..d.info.caps.inputs {
        d.client
            .configure_input(i, Some(kiseki_proto::InputPull::None))
            .unwrap();
    }
    d
}

/// `None` if a vcan device was asked for and the interface is missing.
/// Device 0's host link drops stops while `drop_stops > 0`.
fn rig(kinds: &[Kind]) -> Option<Rig> {
    let drifts = [75.0, -120.0, 40.0];
    let mut hub = Hub::new();
    let drop_stops = Arc::new(AtomicU32::new(0));
    let mut sim = Vec::new();
    let mut links = Vec::new();
    for (i, &k) in kinds.iter().enumerate() {
        let stalled = Arc::new(AtomicBool::new(false));
        match k {
            Kind::Pty => {
                let (master, slave) = serialport::TTYPort::pair().unwrap();
                let path = slave.name().unwrap();
                // Opened before the host's open (which takes the port
                // exclusively).
                let filler = {
                    use std::os::unix::fs::OpenOptionsExt;
                    std::fs::OpenOptions::new()
                        .write(true)
                        .custom_flags(0o4000 | 0o400) // O_NONBLOCK | O_NOCTTY
                        .open(&path)
                        .unwrap()
                };
                let dev_link = Stall {
                    inner: SerialLink::new(master).unwrap(),
                    stalled: stalled.clone(),
                };
                let s = spawn(dev_link, cfg(i, drifts[i % 3]));
                let host = SerialLink::open(&path).unwrap();
                let send_stall = Arc::new(SendStall::default());
                // Only device 0 drops stops.
                let n = if i == 0 {
                    drop_stops.clone()
                } else {
                    Arc::default()
                };
                links.push(
                    hub.attach(DropStops {
                        inner: host,
                        n,
                        stall: send_stall.clone(),
                    })
                    .unwrap(),
                );
                sim.push(Dev {
                    sim: Some(s),
                    stalled,
                    send_stall,
                    filler: Some(filler),
                    _slave: Some(slave),
                });
            }
            Kind::Vcan => {
                #[cfg(target_os = "linux")]
                {
                    use kiseki_link::canlink::CanLink;
                    use kiseki_link::socketcan_io::SocketCanIo;
                    let ifname = std::env::var("KISEKI_VCAN").unwrap_or_else(|_| "vcan0".into());
                    let (Ok(a), Ok(b)) = (SocketCanIo::open(&ifname), SocketCanIo::open(&ifname))
                    else {
                        eprintln!("SKIP: {ifname} not available");
                        return None;
                    };
                    let (h_id, d_id) = (0x120 + 2 * i as u32, 0x121 + 2 * i as u32);
                    let dev_link = Stall {
                        inner: CanLink::new(b, d_id, h_id),
                        stalled: stalled.clone(),
                    };
                    let s = spawn(dev_link, cfg(i, drifts[i % 3]));
                    let host = CanLink::new(a, h_id, d_id);
                    let send_stall = Arc::new(SendStall::default());
                    let n = if i == 0 {
                        drop_stops.clone()
                    } else {
                        Arc::default()
                    };
                    links.push(
                        hub.attach(DropStops {
                            inner: host,
                            n,
                            stall: send_stall.clone(),
                        })
                        .unwrap(),
                    );
                    sim.push(Dev {
                        sim: Some(s),
                        stalled,
                        send_stall,
                        filler: None,
                        _slave: None,
                    });
                }
                #[cfg(not(target_os = "linux"))]
                {
                    eprintln!("SKIP: SocketCAN is Linux only");
                    return None;
                }
            }
        }
    }
    let devs = links
        .into_iter()
        .map(|l| enabled(Device::connect(Client::new(l), 24).unwrap()))
        .collect();
    // The host has the ports open now.
    for d in &mut sim {
        d._slave = None;
    }
    Some(Rig {
        devs,
        sim,
        hub,
        drop_stops,
    })
}

fn run_ok(mv: &TriggeredMove, devs: &mut [Device<HubLink>], hub: &Hub) -> TriggeredReport {
    for _ in 0..10 {
        match run(mv, devs, Some(hub)) {
            Err(HostError::ClockQuality {
                device,
                uncertainty,
            }) => println!("refused: device {device} clock uncertainty {uncertainty:?}"),
            res => return res.unwrap(),
        }
    }
    panic!("clock models stayed too poor for 10 attempts");
}

fn wait_moved(sim: &SimHandle, steps: i64) {
    let t0 = Instant::now();
    while sim.outputs().steps[0] < steps {
        assert!(t0.elapsed() < Duration::from_secs(30), "motor never moved");
        std::thread::sleep(Duration::from_micros(200));
    }
}

fn usteps(p: i128) -> i64 {
    (p >> FRAC_BITS) as i64
}

fn homing_move(travel: u32) -> Vec<WireSegment> {
    let ramp = 100;
    vec![
        segment_from_poly(0.0, V / f64::from(ramp), 0.0, ramp),
        segment_from_poly(V, 0.0, 0.0, travel - ramp),
        decel_to_rest(V, ramp),
    ]
}

/// Endstop on `sensor` input 0, closing when `motor_dev` motor 0 has
/// emitted `at` µsteps.
fn endstop(r: &Rig, sensor: usize, motor_dev: usize, at: i64) {
    let m = r.sim(motor_dev);
    r.sim(sensor).set_input(
        0,
        InputSource::Motor {
            outputs: m.outputs_handle(),
            clock: m.clock(),
            motor: 0,
            steps: at,
            above: true,
        },
    );
}

fn mv(g: GroupRef, motors: &[(usize, u8)], travel: u32, sensor: usize) -> TriggeredMove {
    let segs = homing_move(travel);
    TriggeredMove::new(
        g,
        motors
            .iter()
            .map(|&(device, motor)| MotorMove {
                device,
                motor,
                segments: segs.clone(),
            })
            .collect(),
        TriggerSource {
            device: sensor,
            condition: TriggerCondition::Digital {
                input: 0,
                level: true,
                min_ticks: 0,
            },
        },
    )
}

/// Host relay time (Triggered read -> last stop written), ms.
fn relay_ms(r: &Rig) -> f64 {
    let l = r.hub.relay_log();
    let rec = l.last().expect("no relayed stop");
    rec.sent()
        .unwrap()
        .duration_since(rec.received)
        .as_secs_f64()
        * 1e3
}

fn clean_trigger(kinds: &[Kind]) {
    let _s = serial();
    let Some(mut r) = rig(kinds) else { return };
    endstop(&r, 1, 0, 2000);
    let rep = run_ok(
        &mv(GroupRef { group: 3, seq: 1 }, &[(0, 0), (0, 1)], 4000, 1),
        &mut r.devs,
        &r.hub,
    );
    println!("{rep:#?}");
    assert_eq!(rep.outcome, Outcome::Triggered);
    let s = rep.stops[0];
    assert_eq!((s.device, s.cause), (0, StopCause::StopMessage));
    let lat = s.latency.unwrap();
    let u = rep.reference_uncertainty.unwrap().as_secs_f64();
    println!(
        "{kinds:?}: stop latency {:.3} ms (+- {:.3} ms), relay in host {:.3} ms",
        lat * 1e3,
        u * 1e3,
        relay_ms(&r)
    );
    // No injected delay: well under a few ms (allowing a loaded machine).
    assert!(lat < 5e-3, "latency {lat}");
    // Overshoot = travel during the latency.
    let mt_s = f64::from(r.devs[0].info.caps.motion_tick_ticks) / r.devs[0].clock.rate;
    for m in &rep.motors {
        let o = usteps(m.overshoot.unwrap()) as f64;
        assert!((o - lat / mt_s * V).abs() <= 3.0, "overshoot {o}");
    }
    // Reference against the simulator's ground truth.
    let truth = r.sim(1).input_truth(0).unwrap();
    let (_, truth_steps) = truth.motor.unwrap();
    let m = &rep.motors[0];
    let err = usteps(m.at_trigger.unwrap()) - truth_steps;
    println!(
        "reference error {err:+} usteps (stated {:.2})",
        m.at_trigger_uncertainty.unwrap()
    );
    assert!((err.abs() as f64) <= m.at_trigger_uncertainty.unwrap() + 3.0);
    let st = r.hub.link_stats(0).unwrap();
    println!("motor link write stats {st:?}");
    assert!(r.hub.alive_forwarded() > 0);
    for d in &mut r.devs {
        assert!(d.client.clear_fault().unwrap().is_none());
    }
}

// This test's name is listed in .config/nextest.toml (serial step): rename it there too.
#[test]
fn pty_to_pty_clean_trigger() {
    // Never the system lock directory (review finding 4 of ksk-67fo).
    kiseki_link::owner::private_lock_dir_for_tests();
    clean_trigger(&[Kind::Pty, Kind::Pty]);
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs a vcan interface: ip link add dev vcan0 type vcan && ip link set up vcan0 (or KISEKI_VCAN); run with --run-ignored only"]
fn vcan_sensor_pty_motors_clean_trigger() {
    // Never the system lock directory (review finding 4 of ksk-67fo).
    kiseki_link::owner::private_lock_dir_for_tests();
    clean_trigger(&[Kind::Pty, Kind::Vcan]);
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs a vcan interface: ip link add dev vcan0 type vcan && ip link set up vcan0 (or KISEKI_VCAN); run with --run-ignored only"]
fn vcan_to_vcan_clean_trigger() {
    // Never the system lock directory (review finding 4 of ksk-67fo).
    kiseki_link::owner::private_lock_dir_for_tests();
    clean_trigger(&[Kind::Vcan, Kind::Vcan]);
}

/// Relay latency over pty links, several runs (printed; loose bound).
#[test]
#[ignore = "real-time pty variant of logic covered in virtual time (tests/triggered.rs); run with --ignored"]
fn pty_relay_latency_distribution() {
    // Never the system lock directory (review finding 4 of ksk-67fo).
    kiseki_link::owner::private_lock_dir_for_tests();
    let _s = serial();
    let mut r = rig(&[Kind::Pty, Kind::Pty]).unwrap();
    let mut lats = Vec::new();
    let mut relays = Vec::new();
    for seq in 1..=8u8 {
        r.sim(1).set_input(0, InputSource::Level(false));
        // Positions accumulate: trigger 1500 µsteps past the current one.
        let here = r.sim(0).outputs().steps[0];
        endstop(&r, 1, 0, here + 1500);
        let rep = run_ok(
            &mv(GroupRef { group: 4, seq }, &[(0, 0)], 3000, 1),
            &mut r.devs,
            &r.hub,
        );
        assert_eq!(rep.outcome, Outcome::Triggered, "{rep:#?}");
        lats.push(rep.stops[0].latency.unwrap() * 1e3);
        relays.push(relay_ms(&r));
    }
    lats.sort_by(f64::total_cmp);
    relays.sort_by(f64::total_cmp);
    println!(
        "pty->pty stop latency ms: min {:.3} median {:.3} max {:.3}; host relay ms: min {:.3} median {:.3} max {:.3}",
        lats[0],
        lats[lats.len() / 2],
        lats[lats.len() - 1],
        relays[0],
        relays[relays.len() / 2],
        relays[relays.len() - 1]
    );
    assert!(lats[lats.len() / 2] < 3.0);
}

#[test]
#[ignore = "real-time pty variant of logic covered in virtual time (tests/triggered.rs); run with --ignored"]
fn pty_lost_first_stop_is_resent() {
    // Never the system lock directory (review finding 4 of ksk-67fo).
    kiseki_link::owner::private_lock_dir_for_tests();
    let _s = serial();
    let mut r = rig(&[Kind::Pty, Kind::Pty]).unwrap();
    r.drop_stops.store(1, Ordering::Relaxed);
    endstop(&r, 1, 0, 2000);
    let rep = run_ok(
        &mv(GroupRef { group: 3, seq: 2 }, &[(0, 0)], 8000, 1),
        &mut r.devs,
        &r.hub,
    );
    println!("{rep:#?}");
    assert_eq!(rep.outcome, Outcome::Triggered);
    assert_eq!(rep.stops[0].cause, StopCause::StopMessage);
    assert_eq!(
        r.drop_stops.load(Ordering::Relaxed),
        0,
        "a stop was dropped"
    );
    assert!(r.hub.route_status(GroupRef { group: 3, seq: 2 }).is_none());
    // One resend interval (5 ms host = 25 motion ticks at quarter speed)
    // after a clean stop.
    let lat = rep.stops[0].latency.unwrap();
    println!("latency with one lost stop {:.3} ms", lat * 1e3);
    assert!(lat >= 4e-3, "resend came too early: {lat}");
    assert!(usteps(rep.motors[0].final_position) < 2100);
    assert!(r.devs[0].client.clear_fault().unwrap().is_none());
}

/// The sensor device's link dies mid-move (device gone, pty closed): the
/// host sees the link error and stops the group at once; the motor
/// device's keepalive is the backstop. The run reports the link error.
#[test]
fn pty_sensor_link_dies_mid_move() {
    // Never the system lock directory (review finding 4 of ksk-67fo).
    kiseki_link::owner::private_lock_dir_for_tests();
    let _s = serial();
    let mut r = rig(&[Kind::Pty, Kind::Pty]).unwrap();
    endstop(&r, 1, 0, 100_000);
    let sensor = r.sim[1].sim.take().unwrap();
    let filler = r.sim[1].filler.take();
    let res = std::thread::scope(|s| {
        let sim0 = r.sim[0].sim.as_ref().unwrap();
        s.spawn(move || {
            wait_moved(sim0, 500);
            // Device and its end of the pty gone (as on unplug).
            sensor.stop().unwrap();
            drop(filler);
        });
        let m = mv(GroupRef { group: 2, seq: 1 }, &[(0, 0)], 8000, 1);
        loop {
            match run(&m, &mut r.devs, Some(&r.hub)) {
                Err(HostError::ClockQuality { .. }) => continue,
                res => break res,
            }
        }
    });
    println!("{res:?}");
    match res {
        Err(HostError::Link(e)) => println!("link error reported: {e}"),
        Ok(rep) => {
            // Possible when the death is only seen at disarm.
            match rep.outcome {
                Outcome::Fault(f) => assert_eq!(f.code, FaultCode::KeepaliveLost),
                o => panic!("unexpected outcome {o:?}"),
            }
        }
        Err(e) => panic!("unexpected error {e}"),
    }
    // The motor stopped well before its planned end.
    let p = wait_idle(&mut r, 0, 0);
    println!("stopped at {} usteps", usteps(p.position));
    assert!(usteps(p.position) < 3000, "{}", usteps(p.position));
    let _ = r.devs[0].client.clear_fault().unwrap();
    // The route was removed by the disarm even though the sensor is gone.
    assert!(r.hub.route_status(GroupRef { group: 2, seq: 1 }).is_none());
}

/// The sensor device hangs without closing its link (no data, no error):
/// the motor device's keepalive stops the group and faults.
#[test]
#[ignore = "real-time pty variant of logic covered in virtual time (tests/triggered.rs); run with --ignored"]
fn pty_sensor_silent_stops_via_keepalive() {
    // Never the system lock directory (review finding 4 of ksk-67fo).
    kiseki_link::owner::private_lock_dir_for_tests();
    let _s = serial();
    let mut r = rig(&[Kind::Pty, Kind::Pty]).unwrap();
    endstop(&r, 1, 0, 100_000);
    let rep = std::thread::scope(|s| {
        let sim0 = r.sim[0].sim.as_ref().unwrap();
        let sim1 = r.sim[1].sim.as_ref().unwrap();
        s.spawn(move || {
            wait_moved(sim0, 500);
            sim1.mute(true);
        });
        run_ok(
            &mv(GroupRef { group: 2, seq: 2 }, &[(0, 0)], 8000, 1),
            &mut r.devs,
            &r.hub,
        )
    });
    match rep.outcome {
        Outcome::Fault(f) => assert_eq!(f.code, FaultCode::KeepaliveLost),
        o => panic!("expected keepalive fault, got {o:?}"),
    }
    assert_eq!(rep.stops[0].cause, StopCause::KeepaliveLost);
    assert_eq!(rep.unreachable, [1]);
    assert!(usteps(rep.motors[0].final_position) < 3000);
    assert!(r.devs[0].client.clear_fault().unwrap().is_some());
}

fn wait_idle(r: &mut Rig, d: usize, motor: u8) -> PositionReport {
    let t0 = Instant::now();
    loop {
        let p = r.devs[d]
            .client
            .request::<Position>(&GetPosition { motor })
            .unwrap()
            .unwrap();
        if !p.moving {
            return p;
        }
        assert!(t0.elapsed() < Duration::from_secs(10), "never stopped");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Fill a pty device's input buffer through the extra slave writer (as
/// the host's own writes would on a device that stopped reading); returns
/// bytes written. Zero bytes are frame delimiters: the device drops them
/// once it reads again.
fn fill(f: &mut std::fs::File) -> usize {
    use std::io::Write;
    let mut n = 0;
    // Big chunks, then single bytes up to the last free byte.
    for chunk in [1024, 1] {
        let z = vec![0u8; chunk];
        while let Ok(k) = f.write(&z) {
            n += k;
        }
    }
    n
}

/// Mainboard A (healthy), mainboard B (its link stalls: the device stops
/// reading and its input buffer is full, so every host write to B blocks),
/// toolhead with the sensor. A's relayed stop latency is that of a clean
/// trigger although B's priority writer is blocked from before the
/// trigger. B's keepalive timeout is long here (2 s) so that B, once it
/// reads again, is stopped by the queued stop rather than its keepalive.
// This test's name is listed in .config/nextest.toml (serial step): rename it there too.
#[test]
fn pty_stalled_motor_link_does_not_delay_the_healthy_one() {
    // Never the system lock directory (review finding 4 of ksk-67fo).
    kiseki_link::owner::private_lock_dir_for_tests();
    let _s = serial();
    let mut r = rig(&[Kind::Pty, Kind::Pty, Kind::Pty]).unwrap();
    // Baseline: clean trigger with both motor devices.
    endstop(&r, 2, 0, 1500);
    let both = [(0, 0), (1, 0)];
    let rep = run_ok(
        &mv(GroupRef { group: 5, seq: 1 }, &both, 3000, 2),
        &mut r.devs,
        &r.hub,
    );
    assert_eq!(rep.outcome, Outcome::Triggered, "{rep:#?}");
    let clean = rep
        .stops
        .iter()
        .find(|s| s.device == 0)
        .unwrap()
        .latency
        .unwrap();
    let clean_wait = r.hub.link_stats(0).unwrap().prio_max_wait;

    let here = r.sim(0).outputs().steps[0];
    r.sim(2).set_input(0, InputSource::Level(false));
    endstop(&r, 2, 0, here + 2000);
    let stalled = r.sim[1].stalled.clone();
    let mut filler = r.sim[1].filler.take().unwrap();
    let mut m = mv(GroupRef { group: 5, seq: 2 }, &both, 8000, 2);
    m.keepalive.timeout = Duration::from_secs(2);
    let (n, rep, filler) = std::thread::scope(|s| {
        let sim0 = r.sim[0].sim.as_ref().unwrap();
        let st = stalled.clone();
        let h = s.spawn(move || {
            // Early in the move, ~380 ms before the trigger.
            wait_moved(sim0, here + 100);
            st.store(true, Ordering::Relaxed);
            // Keep it full (the kernel moves buffered input on to the line
            // discipline in the background, freeing room again). Read
            // again after the trigger, before B's writer reaches its 1 s
            // write timeout.
            let t0 = Instant::now();
            let mut n = 0;
            while t0.elapsed() < Duration::from_millis(600) {
                n += fill(&mut filler);
                std::thread::sleep(Duration::from_micros(500));
            }
            st.store(false, Ordering::Relaxed);
            (n, filler)
        });
        let rep = run_ok(&m, &mut r.devs, &r.hub);
        let (n, filler) = h.join().unwrap();
        (n, rep, filler)
    });
    r.sim[1].filler = Some(filler);
    println!("filled {n} bytes; {rep:#?}");
    assert_eq!(rep.outcome, Outcome::Triggered);
    let a = rep.stops.iter().find(|s| s.device == 0).unwrap();
    let b = rep.stops.iter().find(|s| s.device == 1).unwrap();
    assert_eq!(a.cause, StopCause::StopMessage);
    assert_eq!(b.cause, StopCause::StopMessage);
    let (la, lb) = (a.latency.unwrap(), b.latency.unwrap());
    let a_wait = r.hub.link_stats(0).unwrap().prio_max_wait;
    let b_stats = r.hub.link_stats(1).unwrap();
    println!(
        "healthy A: latency {:.3} ms (clean {:.3} ms), stop write wait {a_wait:?} (clean {clean_wait:?}); \
         stalled B: latency {:.1} ms, {b_stats:?}",
        la * 1e3,
        clean * 1e3,
        lb * 1e3
    );
    // B's writer really was blocked, and B's stop came late.
    assert!(
        b_stats.prio_max_wait >= Duration::from_millis(100),
        "{b_stats:?}"
    );
    assert!(lb >= 50e-3, "B was not stalled at the trigger: {lb}");
    // A unaffected: its stop write never waited long, and its latency stays
    // near the clean run's. Coupling to B would cost tens to hundreds of ms
    // (B's bounds above); the 10 ms and 20 ms allowed here (both are wall
    // time) are scheduler wake-up noise on a loaded machine, which alone
    // exceeds 1 ms.
    assert!(la <= clean + 10e-3, "healthy link delayed: {la} vs {clean}");
    assert!(a_wait < Duration::from_millis(20), "{a_wait:?}");
    for d in &mut r.devs {
        assert!(d.client.clear_fault().unwrap().is_none());
    }
}

/// A condition already true at arm time after an earlier move: nothing
/// moves, and the read-back must not compare against the earlier stream.
#[test]
#[ignore = "real-time pty variant of logic covered in virtual time (tests/triggered.rs); run with --ignored"]
fn pty_already_triggered_after_a_move() {
    // Never the system lock directory (review finding 4 of ksk-67fo).
    kiseki_link::owner::private_lock_dir_for_tests();
    let _s = serial();
    let mut r = rig(&[Kind::Pty, Kind::Pty]).unwrap();
    endstop(&r, 1, 0, 1000);
    let rep = run_ok(
        &mv(GroupRef { group: 6, seq: 1 }, &[(0, 0)], 3000, 1),
        &mut r.devs,
        &r.hub,
    );
    assert_eq!(rep.outcome, Outcome::Triggered);
    r.sim(1).set_input(0, InputSource::Level(true));
    let rep = run_ok(
        &mv(GroupRef { group: 6, seq: 2 }, &[(0, 0)], 3000, 1),
        &mut r.devs,
        &r.hub,
    );
    assert_eq!(rep.outcome, Outcome::AlreadyTriggered);
    let m = rep.motors[0];
    assert_eq!(m.final_position, m.start_position);
}

/// Clock samples through the hub: the response instant comes from the
/// reader thread (right after the read), the request instant from just
/// before the link write. Compared, interleaved, with timing the whole
/// request on the caller's side (the old method): the shortest measured
/// round trip is shorter, i.e. less host-side delay inside the samples the
/// clock fit keeps.
#[test]
fn pty_clock_sample_timestamps_are_tighter_than_caller_side() {
    // Never the system lock directory (review finding 4 of ksk-67fo).
    kiseki_link::owner::private_lock_dir_for_tests();
    let _s = serial();
    let mut r = rig(&[Kind::Pty]).unwrap();
    let c = &mut r.devs[0].client;
    // Paired: both stamps of one exchange. The reader-side stamps (send,
    // and the hub reader's arrival time) lie inside the caller-side
    // interval of the same exchange, so the reader-side RTT is never wider:
    // a property of the code, true under any load. (An earlier version
    // compared the minima of two separate sets of exchanges; scheduling
    // noise under load made that fail on `main`, ksk-74xx.)
    let (mut new, mut old) = (Vec::new(), Vec::new());
    for i in 0..200 {
        let c0 = Instant::now();
        let (t0, _, t1) = c.clock_sample().unwrap();
        let c1 = Instant::now();
        assert!(
            c0 <= t0 && t0 <= t1 && t1 <= c1,
            "sample {i}: reader-side stamps outside the caller's interval"
        );
        new.push(t1.duration_since(t0).as_secs_f64() * 1e6);
        old.push(c1.duration_since(c0).as_secs_f64() * 1e6);
        std::thread::sleep(Duration::from_micros(500));
    }
    for v in [&mut new, &mut old] {
        v.sort_by(f64::total_cmp);
    }
    let q = |v: &[f64], f: f64| v[((v.len() - 1) as f64 * f) as usize];
    println!(
        "pty via hub, RTT us: reader-side stamps min {:.1} median {:.1} p90 {:.1}; caller-side min {:.1} median {:.1} p90 {:.1}",
        q(&new, 0.0),
        q(&new, 0.5),
        q(&new, 0.9),
        q(&old, 0.0),
        q(&old, 0.5),
        q(&old, 0.9)
    );
    // The clock fit keeps the low-RTT samples, so the minimum is what
    // matters; paired, it can only be lower or equal.
    assert!(q(&new, 0.0) <= q(&old, 0.0));
}

/// Error path with one stalled motor link: mainboard B's link stops taking
/// data right at B's stream start (the request is lost after blocking), so
/// the move fails while mainboard A already moves. The guard must stop A at
/// once through A's priority path, not after B's blocked sends (B is
/// device 0, first in member order).
#[test]
#[ignore = "real-time pty variant of logic covered in virtual time (tests/triggered.rs); run with --ignored"]
fn pty_error_path_stops_the_healthy_device_promptly() {
    // Never the system lock directory (review finding 4 of ksk-67fo).
    kiseki_link::owner::private_lock_dir_for_tests();
    let _s = serial();
    let mut r = rig(&[Kind::Pty, Kind::Pty, Kind::Pty]).unwrap();
    r.sim(2).set_input(0, InputSource::Level(false));
    // A's motors first in the move so A is started before B's start.
    let m = mv(GroupRef { group: 8, seq: 1 }, &[(1, 0), (0, 0)], 8000, 2);
    // B: the start blocks 300 ms and is lost (request timeout follows);
    // everything else to B blocks until 1.2 s after that.
    r.sim[0]
        .send_stall
        .arm(Duration::from_millis(300), Duration::from_millis(1200));
    let a_stopped = Arc::new(std::sync::Mutex::new(None::<Instant>));
    let done = Arc::new(AtomicBool::new(false));
    let (res, t_ret) = std::thread::scope(|s| {
        let sim_a = r.sim[1].sim.as_ref().unwrap();
        let (st, dn) = (a_stopped.clone(), done.clone());
        s.spawn(move || {
            // Last instant A's step count changed.
            let mut last = sim_a.outputs().steps[0];
            while !dn.load(Ordering::Relaxed) {
                let n = sim_a.outputs().steps[0];
                if n != last {
                    last = n;
                    *st.lock().unwrap() = Some(Instant::now());
                }
                std::thread::sleep(Duration::from_micros(500));
            }
        });
        let res = loop {
            match run(&m, &mut r.devs, Some(&r.hub)) {
                Err(HostError::ClockQuality { .. }) => continue,
                res => break res,
            }
        };
        let t_ret = Instant::now();
        std::thread::sleep(Duration::from_millis(50));
        done.store(true, Ordering::Relaxed);
        (res, t_ret)
    });
    println!("{res:?}");
    assert!(res.is_err(), "the move must fail: {res:?}");
    let t0 = r.sim[0]
        .send_stall
        .since()
        .expect("B's start was never sent");
    let a_stop = a_stopped.lock().unwrap().expect("A never moved");
    let stop_ms = a_stop.duration_since(t0).as_secs_f64() * 1e3;
    let ret_ms = t_ret.duration_since(t0).as_secs_f64() * 1e3;
    println!("A stopped {stop_ms:.0} ms after B stalled; run returned after {ret_ms:.0} ms");
    // Error at ~300 ms + 500 ms request timeout; A stops right then. A
    // stop sent through B's link first (the old guard) would have waited
    // for B's blocked send until 1200 ms; B's disarm still waits for it.
    assert!(stop_ms < 1000.0, "A stopped late: {stop_ms} ms");
    assert!(
        ret_ms - stop_ms > 300.0,
        "A not stopped before B's blocked sends"
    );
    let p = wait_idle(&mut r, 1, 0);
    assert!(usteps(p.position) < 8000);
    for d in &mut r.devs {
        let _ = d.client.clear_fault();
    }
}

/// `Hub::drop` returns promptly with a CAN message cut off mid-way on a
/// real SocketCAN socket (opt-in, needs vcan).
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs a vcan interface: ip link add dev vcan0 type vcan && ip link set up vcan0 (or KISEKI_VCAN); run with --run-ignored only"]
fn vcan_hub_drop_with_a_partial_message() {
    // Never the system lock directory (review finding 4 of ksk-67fo).
    kiseki_link::owner::private_lock_dir_for_tests();
    use kiseki_link::can::{CanFrameIo, Fragmenter};
    use kiseki_link::canlink::CanLink;
    use kiseki_link::socketcan_io::SocketCanIo;
    let ifname = std::env::var("KISEKI_VCAN").unwrap_or_else(|_| "vcan0".into());
    let (Ok(a), Ok(mut b)) = (SocketCanIo::open(&ifname), SocketCanIo::open(&ifname)) else {
        eprintln!("SKIP: {ifname} not available");
        return;
    };
    let mut hub = Hub::new();
    let _l = hub.attach(CanLink::new(a, 0x150, 0x151)).unwrap();
    let first = Fragmenter::new(0x151)
        .frames(&[1u8; 20])
        .unwrap()
        .next()
        .unwrap();
    b.try_send_frame(&first).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    let t0 = Instant::now();
    drop(hub);
    assert!(
        t0.elapsed() < Duration::from_millis(200),
        "{:?}",
        t0.elapsed()
    );
}
