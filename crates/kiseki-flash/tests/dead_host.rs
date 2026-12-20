// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! ksk-nku4 review finding 2: the flash step's state check must not keep a
//! dead host's board alive. A host enables every driver and turns a heater
//! on, then dies; the flash step is retried every 2 s for 60 s against the
//! board (a user following the refusal's advice). Every request it sends is
//! a read (`Liveness::Never`), checked on the wire; the drivers release at
//! the board's host-loss timeout and the heater at its own deadline, as if
//! nobody had asked. Simulated device in virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_flash::env::{BoardState, PRE_FLASH_REQUESTS, read_state};
use kiseki_flash::{
    Env, ExitKind, ExtCommand, LinkClass, Method, Request, Session, Target, flash, plan,
};
use kiseki_host::{Client, World};
use kiseki_link::vlink::{VirtualLink, link_pair};
use kiseki_link::{BlockingLink, Link};
use kiseki_proto::identity::Identity;
use kiseki_proto::*;
use kiseki_sim::{SimChannelSpec, SimConfig, SimHandle, SimThermalSpec, spawn_virtual};
use kiseki_thermal::plant::PlantParams;
use kiseki_thermal::sensor::{Curve, Divider};
use kiseki_time::Clock;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A link that records the key of every message the host sends.
struct Recording {
    inner: VirtualLink,
    sent: Arc<Mutex<Vec<WireKey>>>,
}

impl Link for Recording {
    type Error = <VirtualLink as Link>::Error;
    fn mtu(&self) -> usize {
        self.inner.mtu()
    }
    fn send(&mut self, msg: &[u8]) -> Result<(), Self::Error> {
        if let Ok((h, _)) = split(msg) {
            self.sent.lock().unwrap().push(h.key);
        }
        self.inner.send(msg)
    }
    fn try_recv(&mut self, buf: &mut [u8]) -> Result<Option<usize>, Self::Error> {
        self.inner.try_recv(buf)
    }
}

impl BlockingLink for Recording {
    fn clock(&self) -> Clock {
        self.inner.clock()
    }
    fn recv_timeout(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<usize>, Self::Error> {
        self.inner.recv_timeout(buf, timeout)
    }
}

type Shared = Rc<RefCell<Client<Recording>>>;

struct SharedSession(Shared);

impl Session for SharedSession {
    fn identify(&mut self) -> Result<Identity, String> {
        self.0
            .borrow_mut()
            .identify_stable()
            .map_err(|e| e.to_string())
    }
    fn read_state(&mut self) -> Result<BoardState, String> {
        read_state(&mut self.0.borrow_mut())
    }
}

/// The machine: the board on one by-id path, no probe attached, no
/// terminal.
struct VtEnv {
    client: Shared,
    id: String,
    said: Vec<String>,
    ran: Vec<String>,
}

impl Env for VtEnv {
    fn clock(&self) -> Clock {
        self.client.borrow().clock().clone()
    }
    fn usb_devices(&self) -> Vec<(String, PathBuf)> {
        vec![(self.id.clone(), PathBuf::from("/dev/sim-board"))]
    }
    fn usb_path(&self, _: &Path) -> Option<String> {
        None
    }
    fn open(&mut self, _: &str) -> Result<Box<dyn Session>, String> {
        Ok(Box::new(SharedSession(self.client.clone())))
    }
    fn run(&mut self, cmd: &ExtCommand, _: Duration) -> Result<Option<i32>, String> {
        self.ran.push(cmd.render());
        Ok(Some(1))
    }
    fn capture(&mut self, cmd: &ExtCommand, _: Duration) -> Result<(Option<i32>, String), String> {
        self.ran.push(cmd.render());
        Ok((Some(0), "No debug probes were found.\n".into()))
    }
    fn interactive(&self) -> bool {
        false
    }
}
impl kiseki_term::Term for VtEnv {
    fn line(&mut self, line: &str) {
        self.said.push(kiseki_term::plain(line));
    }
    fn confirm(&mut self, _: &str) -> bool {
        false
    }
}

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

/// The dead host: drivers set up and enabled on every motor, the heater
/// configured and on (deadline 2 s ahead). Returns the shared client (the
/// flash step's link), the simulator, the recorded keys and the virtual
/// time of the dead host's last message.
fn dead_host() -> (
    Shared,
    SimHandle,
    Arc<Mutex<Vec<WireKey>>>,
    std::time::Instant,
) {
    let clock = World::new(23);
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
        unique_id: b"dead-host-uid".to_vec(),
        ..SimConfig::default()
    };
    let sim = spawn_virtual(d, cfg);
    let sent = Arc::new(Mutex::new(Vec::new()));
    let mut c = Client::new(Recording {
        inner: h,
        sent: sent.clone(),
    });
    let caps = c.identify().unwrap().caps;
    kiseki_host::tmc2209::setup_all(&mut c, &kiseki_host::tmc2209::Settings::new(0.11, 0.5))
        .unwrap();
    for m in 0..caps.motors {
        assert!(c.enable_motor(m, true).unwrap().enabled);
    }
    c.configure_heater(&heater_config()).unwrap();
    let now = c.request::<GetClock>(&()).unwrap().tick;
    c.set_heater(0, u16::MAX, now.wrapping_add(2 * caps.tick_rate_hz))
        .unwrap();
    c.request::<GetClock>(&()).unwrap();
    let clk = c.clock().clone();
    clk.sleep(Duration::from_millis(50));
    assert!(sim.thermal().lock().unwrap().heater_on[0], "heater on");
    assert!(sim.outputs().enabled.iter().all(|e| *e));
    let last = clk.now() - Duration::from_millis(50);
    sent.lock().unwrap().clear();
    (Rc::new(RefCell::new(c)), sim, sent, last)
}

fn target(id: &str, build_hash: u64) -> Target {
    Target {
        device: Some("mcu".into()),
        id: Some(id.into()),
        previous_id: None,
        chip_suffix: false,
        config_path: None,
        link: LinkClass::Usb,
        board: "btt-skr-mini-e3-v3.0".into(),
        chip: "STM32G0B1RE".into(),
        rp2040: false,
        bootloader: "katapult".into(),
        elf: PathBuf::from("/fw/kiseki-fw-stm32"),
        build_hash,
        can_interface: None,
        can_bitrate: None,
        uart_baud: None,
        katapult_baud: None,
        prebuilt: false,
        bridge: None,
        app_start: 0x0800_2000,
        flash_end: 0x0808_0000,
    }
}

#[test]
fn flash_retried_every_two_seconds_does_not_keep_a_dead_hosts_board_on() {
    kiseki_link::owner::private_lock_dir_for_tests();
    let (client, sim, sent, last) = dead_host();
    let id = client.borrow().identity().unwrap().device_id.to_string();
    // The image's hash is the running one's: the flash goes on to the
    // state reads (another hash is refused before them, K-622).
    let hash = client.borrow().identity().unwrap().build_hash;
    let clk = client.borrow().clock().clone();
    let mut env = VtEnv {
        client: client.clone(),
        id: id.clone(),
        said: Vec::new(),
        ran: Vec::new(),
    };
    let p = plan(
        target(&id, hash),
        Request {
            method: Some(Method::ProbeRs),
            ..Default::default()
        },
    )
    .unwrap();
    let mut released = None;
    let mut heater_off: Option<Duration> = None;
    let mut refusals: Vec<(Duration, String)> = Vec::new();
    let mut next = clk.now();
    while clk.elapsed(last) < Duration::from_secs(60) {
        if clk.now() >= next && released.is_none() {
            let e = flash(&p, &mut env).unwrap_err();
            assert_eq!(e.kind, ExitKind::Refused, "{e}");
            refusals.push((clk.elapsed(last), e.message.to_string()));
            next += Duration::from_secs(2);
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
    let released = released.expect("drivers never released");
    let heater_off = heater_off.expect("heater never off");
    println!("released {released:?}, heater off {heater_off:?}");
    for (at, m) in &refusals {
        println!("{at:?}: {m}");
    }
    // The bound: the default timeout from the dead host's last message.
    // Samples are taken between attempts, so the release is seen at most
    // one attempt late.
    let t = Duration::from_millis(u64::from(HOST_TIMEOUT_DEFAULT_MS));
    assert!(released >= t - Duration::from_millis(20), "{released:?}");
    assert!(released <= t + Duration::from_secs(1), "{released:?}");
    assert!(heater_off <= Duration::from_millis(2_600), "{heater_off:?}");
    // What the user saw: the enabled drivers until the host-loss timeout,
    // never the heater (the flash tool does not read it). Never a probe
    // call.
    assert!(!refusals.is_empty());
    for (at, m) in &refusals {
        assert!(m.contains("enabled and holding"), "{at:?}: {m}");
        assert!(!m.to_lowercase().contains("heater"), "{at:?}: {m}");
    }
    // After the timeout the board is idle with its heater still configured
    // but silent: the state is known (no thermal report is waited for), so
    // the run is not refused for an unknown state. It goes on to the
    // probe, which finds none here.
    let e = flash(&p, &mut env).unwrap_err();
    assert!(
        e.message.to_string().contains("no debug probe found"),
        "{e}"
    );
    assert!(
        !e.message.to_string().contains("state is unknown")
            && !e.message.to_string().to_lowercase().contains("heater"),
        "{e}"
    );
    let state = read_state(&mut client.borrow_mut()).unwrap();
    assert!(
        state.enabled.is_empty() && state.moving.is_empty(),
        "{state:?}"
    );
    // Only the read-only probe listing ran, never a write.
    assert_eq!(env.ran, ["probe-rs list"], "{:?}", env.ran);
    // Every request sent is one of the pre-flash reads, and each of them
    // is a read in the liveness table.
    let sent = sent.lock().unwrap();
    assert!(!sent.is_empty());
    for k in sent.iter() {
        assert!(
            PRE_FLASH_REQUESTS.iter().any(|p| p.0 == k.0),
            "key {:#04x} sent before a flash is not in PRE_FLASH_REQUESTS",
            k.0
        );
        assert_eq!(host_liveness(*k), Some(Liveness::Never), "{:#04x}", k.0);
    }
    for p in PRE_FLASH_REQUESTS {
        assert_eq!(host_liveness(*p), Some(Liveness::Never));
    }
}
