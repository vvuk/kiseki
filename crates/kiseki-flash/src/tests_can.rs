// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Katapult over CAN (slice 4) end to end in virtual time: a simulated
//! Kiseki CAN device (`kiseki_sim::spawn_can_virtual`, real fw-core
//! discovery and node link) on an in-memory bus that, on the bootloader
//! request, leaves the bus; a simulated Katapult node with the UUID its
//! chip id gives appears in its place, is flashed, and after COMPLETE a
//! new simulated device with the build hash written comes back. Other
//! Katapult nodes, a stale node holding id 128 and another firmware's node
//! share the bus.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use crate::env::{Env, ExtCommand, Session};
use crate::katapult::can::{CanPort, Uuid, uuid_hex};
use crate::katapult::cansim::{
    BeforeFrame, CanFault, CanKatapult, CanOther, SharedNode, SharedOther, attach, attach_other,
};
use crate::katapult::proto::ConnectInfo;
use crate::katapult::sim::SimKatapult;
use kiseki_link::can::{CanFrame, CanFrameIo};
use kiseki_link::membus::{MemBusEnd, MemCanBus};
use kiseki_link::vlink::VirtualIo;
use kiseki_proto::DeviceId;
use kiseki_proto::identity::{katapult_can_uuid, uid_hash};
use kiseki_sim::{SimConfig, SimHandle, spawn_can_virtual};
use kiseki_time::{Clock, World};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The EBB36's must-match word on CAN over two config hashes (K-622): an
/// image with other options only, a note.
const OLD: u64 = 0x0078_0885_0bad_0001;
const NEW: u64 = 0x0078_0885_600d_0002;
const START: u32 = 0x0800_2000;
const UID: [u8; 12] = [9, 8, 7, 6, 5, 4, 3, 2, 1, 0, 0xAA, 0x55];

fn image() -> Vec<u8> {
    (0..3000u32).map(|i| (i * 13 % 251) as u8).collect()
}

fn uuid() -> Uuid {
    katapult_can_uuid(uid_hash(&UID))
}

fn ebb_katapult(old: &[u8]) -> SimKatapult {
    SimKatapult::new(
        ConnectInfo {
            protocol: 0x0001_0000,
            app_start: START,
            block_size: 64,
            mcu: "stm32g0b1xx".into(),
            version: "sim".into(),
        },
        120 * 1024,
        2048,
        old,
    )
}

/// `chip_suffix`: the image is chip-suffixed (prefix `tool`).
fn sim_cfg_suffix(uid: &[u8], hash: u64, chip_suffix: bool) -> SimConfig {
    let mut c = SimConfig {
        device_id: DeviceId::new("tool").unwrap(),
        chip_suffix,
        unique_id: uid.to_vec(),
        link: kiseki_proto::LinkKind::Can,
        ..SimConfig::default()
    };
    c.resources.board_hash = hash;
    c
}

/// The bus with the board on it.
struct Bench {
    clock: Clock,
    bus: MemCanBus,
    /// The board's Katapult node (absent while Kiseki runs).
    node: SharedNode,
    /// Simulated Kiseki devices (the running one, later the new image).
    devices: Arc<Mutex<Vec<SimHandle>>>,
    _ends: Vec<Arc<Mutex<MemBusEnd>>>,
    /// Other nodes on the bus.
    others: Vec<SharedNode>,
}

/// The board runs Kiseki (`kiseki`) or waits in Katapult already; after
/// COMPLETE a device with `back` (build hash) appears, unless `None`.
fn bench(uid: &[u8], kiseki: bool, back: Option<u64>) -> Bench {
    bench_suffix(uid, kiseki, back, false, false)
}

/// [`bench`] with the running image (`old_suffix`) and the new one
/// (`new_suffix`) chip-suffixed or not.
fn bench_suffix(
    uid: &[u8],
    kiseki: bool,
    back: Option<u64>,
    old_suffix: bool,
    new_suffix: bool,
) -> Bench {
    bench_with(uid, kiseki, back, old_suffix, new_suffix, |_| {})
}

/// [`bench_suffix`] with `new` applied to the new image's simulated device
/// (its schema hash, its image id).
fn bench_with(
    uid: &[u8],
    kiseki: bool,
    back: Option<u64>,
    old_suffix: bool,
    new_suffix: bool,
    new: impl Fn(&mut SimConfig) + Send + Sync + 'static,
) -> Bench {
    bench_full(uid, kiseki, back, old_suffix, new_suffix, |_| {}, new)
}

/// [`bench_with`] with `old` applied to the running image's simulated
/// device too (another schema, no chip-id message: K-924).
fn bench_full(
    uid: &[u8],
    kiseki: bool,
    back: Option<u64>,
    old_suffix: bool,
    new_suffix: bool,
    old: impl Fn(&mut SimConfig),
    new: impl Fn(&mut SimConfig) + Send + Sync + 'static,
) -> Bench {
    let clock = World::new(11);
    let bus = MemCanBus::new(&clock, 11);
    bus.set_latency(Duration::from_micros(150), Duration::from_micros(50));
    let devices: Arc<Mutex<Vec<SimHandle>>> = Arc::new(Mutex::new(Vec::new()));
    if kiseki {
        let mut cfg = sim_cfg_suffix(uid, OLD, old_suffix);
        old(&mut cfg);
        devices
            .lock()
            .unwrap()
            .push(spawn_can_virtual(bus.endpoint(), &clock, cfg));
    }
    let mut k = CanKatapult::new(
        katapult_can_uuid(uid_hash(uid)),
        ebb_katapult(&[0x11; 4096]),
    );
    k.present = !kiseki;
    let node: SharedNode = Arc::new(Mutex::new(k));
    // The switch: the node appears once the Kiseki device left the bus
    // (it reset into the bootloader); after COMPLETE the new image boots.
    let (d2, b2, c2, uid2) = (devices.clone(), bus.clone(), clock.clone(), uid.to_vec());
    let came = Arc::new(AtomicBool::new(false));
    let gone_once = Arc::new(AtomicBool::new(!kiseki));
    let before: BeforeFrame = Arc::new(move |n: &mut CanKatapult| {
        if !gone_once.load(Ordering::SeqCst) {
            let gone = d2
                .lock()
                .unwrap()
                .first()
                .is_some_and(SimHandle::is_finished);
            if gone {
                gone_once.store(true, Ordering::SeqCst);
                n.reset();
            }
        }
        if n.dev.completed
            && !came.swap(true, Ordering::SeqCst)
            && let Some(h) = back
        {
            let mut cfg = sim_cfg_suffix(&uid2, h, new_suffix);
            new(&mut cfg);
            let dev = spawn_can_virtual(b2.endpoint(), &c2, cfg);
            d2.lock().unwrap().push(dev);
        }
    });
    let end = attach(&bus, node.clone(), Some(before));
    Bench {
        clock,
        bus,
        node,
        devices,
        _ends: vec![end],
        others: Vec::new(),
    }
}

impl Bench {
    /// Another Katapult node on the bus.
    fn other(&mut self, u: Uuid, holds: Option<u8>) -> SharedNode {
        let mut k = CanKatapult::new(u, ebb_katapult(&[0x77; 256]));
        k.node = holds;
        let n: SharedNode = Arc::new(Mutex::new(k));
        self._ends.push(attach(&self.bus, n.clone(), None));
        self.others.push(n.clone());
        n
    }

    /// Another board's Katapult node that appears (unassigned) when the
    /// Kiseki device leaves the bus, as if a second board reset with it.
    fn resets_too(&mut self, u: Uuid) -> SharedNode {
        let mut k = CanKatapult::new(u, ebb_katapult(&[0x77; 256]));
        k.present = false;
        let n: SharedNode = Arc::new(Mutex::new(k));
        let d = self.devices.clone();
        let hook: BeforeFrame = Arc::new(move |n: &mut CanKatapult| {
            if !n.present
                && d.lock()
                    .unwrap()
                    .first()
                    .is_some_and(SimHandle::is_finished)
            {
                n.reset();
            }
        });
        self._ends.push(attach(&self.bus, n.clone(), Some(hook)));
        self.others.push(n.clone());
        n
    }

    /// Another firmware's node: answers every query with a last byte
    /// other than 0x11, and talks on 0x3F1 and 0x123 now and then.
    fn stranger(&mut self) {
        let e = Arc::new(Mutex::new(self.bus.endpoint()));
        let e2 = e.clone();
        e.lock().unwrap().set_delivery_hook(Arc::new(move || {
            let Ok(mut e) = e2.lock() else { return };
            while let Ok(Some(f)) = e.try_recv_frame() {
                if f.id == crate::katapult::can::ADMIN_ID && f.bytes() == [0] {
                    let r = CanFrame::new(0x3F1, &[0x20, 9, 9, 9, 9, 9, 9, 0x15]).unwrap();
                    let _ = e.try_send_frame(&r);
                    let _ = e.try_send_frame(&CanFrame::new(0x123, &[1, 2]).unwrap());
                }
            }
        }));
        self._ends.push(e);
    }
}

/// A frame port on the in-memory bus with the receive filters applied.
struct FiltPort {
    end: MemBusEnd,
    filters: Vec<(u32, u32)>,
    /// Every send fails once this node was rebooted.
    fail_after: Option<SharedOther>,
}

impl CanPort for FiltPort {
    fn send(&mut self, f: &CanFrame) -> Result<(), String> {
        if self
            .fail_after
            .as_ref()
            .is_some_and(|o| o.lock().unwrap().rebooted > 0)
        {
            return Err("No buffer space available (os error 105)".into());
        }
        self.end.try_send_frame(f).map_err(|e| format!("{e:?}"))
    }
    fn recv(&mut self, wait: Duration) -> Result<Option<CanFrame>, String> {
        let clock = self.end.clock();
        let end = clock.now() + wait;
        loop {
            let left = end.saturating_duration_since(clock.now());
            let f = kiseki_link::mem::BlockingCanIo::recv_frame_timeout(&mut self.end, left)
                .map_err(|e| format!("{e:?}"))?;
            match f {
                Some(f)
                    if self.filters.is_empty()
                        || self.filters.iter().any(|&(id, m)| f.id & m == id & m) =>
                {
                    return Ok(Some(f));
                }
                Some(_) => {}
                None => return Ok(None),
            }
            if left.is_zero() {
                return Ok(None);
            }
        }
    }
}

struct CanEnv {
    b: Bench,
    log: Vec<String>,
    interactive: bool,
    answer: bool,
    asked: u32,
    /// Interrupted once the board's Katapult holds this many blocks.
    interrupt_after_blocks: Option<usize>,
    /// Interrupted once the Kiseki device has left the bus (the bootloader request was sent).
    interrupt_after_reset: bool,
    /// Interrupted once this other firmware's node was asked to reboot.
    interrupt_after_reboot: Option<SharedOther>,
    /// The CAN ports fail to send once this node was asked to reboot.
    fail_after_reboot: Option<SharedOther>,
    elf: Vec<u8>,
    /// What the image file holds after the first read, and the reads.
    elf_later: Option<Vec<u8>>,
    reads: std::cell::Cell<usize>,
    /// Made present (reset into Katapult) at every question: a node that
    /// appears while the user answers (K-924 review finding 2).
    on_confirm: Option<SharedNode>,
    /// Questions containing this are answered no (the others `answer`).
    deny: Option<&'static str>,
    /// Given a node id (its own host took it) at every question (K-925).
    on_confirm_other: Option<SharedOther>,
}

impl CanEnv {
    fn new(b: Bench) -> Self {
        CanEnv {
            b,
            log: Vec::new(),
            interactive: false,
            answer: true,
            asked: 0,
            interrupt_after_blocks: None,
            interrupt_after_reset: false,
            interrupt_after_reboot: None,
            fail_after_reboot: None,
            elf: crate::image::tests::elf(&[(START, &image())]),
            elf_later: None,
            reads: std::cell::Cell::new(0),
            on_confirm: None,
            deny: None,
            on_confirm_other: None,
        }
    }
    fn said(&self, p: &str) -> bool {
        self.log.iter().any(|l| l.contains(p))
    }
}

impl Env for CanEnv {
    fn clock(&self) -> Clock {
        self.b.clock.clone()
    }
    fn usb_devices(&self) -> Vec<(String, PathBuf)> {
        Vec::new()
    }
    fn usb_path(&self, _p: &Path) -> Option<String> {
        None
    }
    fn open(&mut self, path: &str) -> Result<Box<dyn Session>, String> {
        panic!("no serial device on the CAN path: {path}")
    }
    fn run(&mut self, c: &ExtCommand, _t: Duration) -> Result<Option<i32>, String> {
        panic!("no tool runs: {}", c.render())
    }
    fn capture(&mut self, c: &ExtCommand, _t: Duration) -> Result<(Option<i32>, String), String> {
        panic!("no tool runs: {}", c.render())
    }
    fn interactive(&self) -> bool {
        self.interactive
    }

    fn interrupted(&self) -> bool {
        (self.interrupt_after_reset
            && self
                .b
                .devices
                .lock()
                .unwrap()
                .first()
                .is_some_and(SimHandle::is_finished))
            || self
                .interrupt_after_reboot
                .as_ref()
                .is_some_and(|o| o.lock().unwrap().rebooted > 0)
            || self
                .interrupt_after_blocks
                .is_some_and(|n| self.b.node.lock().unwrap().dev.block_addrs.len() >= n)
    }
    fn can_port(
        &mut self,
        iface: &str,
        filters: &[(u32, u32)],
    ) -> Result<Box<dyn CanPort>, String> {
        assert!(iface.starts_with("vcan-test"), "{iface}");
        Ok(Box::new(FiltPort {
            end: self.b.bus.endpoint(),
            filters: filters.to_vec(),
            fail_after: self.fail_after_reboot.clone(),
        }))
    }
    fn read_image(&self, _elf: &Path) -> Result<Vec<u8>, String> {
        let n = self.reads.replace(self.reads.get() + 1);
        Ok(match (&self.elf_later, n) {
            (Some(later), 1..) => later.clone(),
            _ => self.elf.clone(),
        })
    }
}
impl kiseki_term::Term for CanEnv {
    fn line(&mut self, line: &str) {
        self.log.push(kiseki_term::plain(line));
    }
    fn confirm(&mut self, prompt: &str) -> bool {
        self.asked += 1;
        if let Some(n) = &self.on_confirm {
            n.lock().unwrap().reset();
        }
        if let Some(n) = &self.on_confirm_other {
            n.lock().unwrap().node = Some(3);
        }
        self.log.push(format!("? {prompt}"));
        self.answer && !self.deny.is_some_and(|d| prompt.contains(d))
    }
}

fn target(iface: &str) -> Target {
    Target {
        device: Some("tool".into()),
        id: Some("tool".into()),
        previous_id: None,
        chip_suffix: false,
        config_path: None,
        link: LinkClass::Can,
        board: "btt-ebb36-v1.2".into(),
        chip: "STM32G0B1CB".into(),
        rp2040: false,
        bootloader: "katapult".into(),
        elf: PathBuf::from("/fw/kiseki-fw-stm32"),
        build_hash: NEW,
        can_interface: Some(iface.into()),
        can_bitrate: None,
        uart_baud: None,
        katapult_baud: None,
        prebuilt: false,
        bridge: None,
        app_start: START,
        flash_end: 0x0802_0000,
    }
}

fn run_req(e: &mut CanEnv, iface: &str, r: Request) -> Result<String, Failure> {
    run_target(e, target(iface), r)
}

fn run_target(e: &mut CanEnv, t: Target, r: Request) -> Result<String, Failure> {
    kiseki_link::owner::private_lock_dir_for_tests();
    let mut p = plan(t, r)?;
    assert_eq!(p.method, Method::Katapult);
    p.timeouts.come_back = Duration::from_secs(3);
    p.timeouts.bootloader = Duration::from_secs(3);
    flash(&p, e)
}

fn written(e: &CanEnv) -> bool {
    let n = e.b.node.lock().unwrap();
    n.dev.image(image().len()) == image().as_slice()
}

#[test]
fn flashes_by_the_computed_uuid_and_comes_back() {
    let mut e = CanEnv::new(bench(&UID, true, Some(NEW)));
    let r = run_req(&mut e, "vcan-test0", Request::default());
    assert!(
        r.as_ref().is_ok_and(|m| m.contains("ready as 'tool'")),
        "{r:?}\n{:#?}",
        e.log
    );
    assert!(written(&e));
    let n = e.b.node.lock().unwrap();
    assert!(n.dev.completed);
    assert_eq!(n.clears_seen, 0, "the clear command is never sent");
    assert!(
        n.dev
            .commands
            .contains(&crate::katapult::proto::GET_CANBUS_ID)
    );
    drop(n);
    assert!(e.said(&format!("Found Katapult node {}", uuid_hex(&uuid()))));
}

/// The simulated device's `kiseki/describe` and the host's computation of
/// the chip-id hash agree (decision 1): the UUID the tool addresses is the
/// one from the UID the simulator was given.
#[test]
fn simulator_describe_and_host_hash_agree() {
    let b = bench(&UID, true, None);
    let mut port = crate::env::DynCan(Box::new(FiltPort {
        end: b.bus.endpoint(),
        filters: Vec::new(),
        fail_after: None,
    }));
    let (scan, mut links) = kiseki_host::can_discovery::bring_up(
        &mut port,
        &b.clock,
        &kiseki_host::can_discovery::DiscoveryOptions::default(),
        false,
        |n| {
            let (tx, rx) = kiseki_link::can_discovery::node_ids(n);
            Ok(kiseki_link::canlink::CanLink::with_clock(
                b.bus.endpoint(),
                tx,
                rx,
                b.clock.clone(),
            ))
        },
    )
    .unwrap();
    let node = scan.devices[0].node.unwrap();
    let link = links
        .swap_remove(links.iter().position(|(n, _)| *n == node).unwrap())
        .1;
    let mut c = kiseki_host::Client::new(link);
    let st = crate::env::read_state(&mut c).unwrap();
    assert_eq!(st.uid_hash, Some(uid_hash(&UID)));
    assert_eq!(katapult_can_uuid(st.uid_hash.unwrap()), uuid());
}

/// Other Katapult nodes waiting, a stale node holding id 128 and another
/// firmware's node: only the board's node is addressed; the stale node
/// drops 128 at the set-id; nobody else hears a command.
#[test]
fn crowded_bus_addresses_only_ours() {
    let mut b = bench(&UID, true, Some(NEW));
    let waiting = b.other([1, 1, 1, 1, 1, 1], None);
    let stale = b.other([2, 2, 2, 2, 2, 2], Some(128));
    b.stranger();
    let mut e = CanEnv::new(b);
    let r = run_req(&mut e, "vcan-test1", Request::default());
    assert!(r.is_ok(), "{r:?}\n{:#?}", e.log);
    assert!(written(&e));
    assert!(
        e.said("Ignoring 1 other Katapult node(s) on vcan-test1: 010101010101"),
        "{:#?}",
        e.log
    );
    let w = waiting.lock().unwrap();
    assert!(w.dev.commands.is_empty() && w.node.is_none());
    let s = stale.lock().unwrap();
    assert!(s.dev.commands.is_empty(), "the stale node heard no command");
    assert_eq!(s.node, None, "the set-id freed 128 from the stale node");
}

/// Lost and corrupted CAN frames on the node stream: slice 2's resend rule
/// carries the session through.
#[test]
fn stream_faults_are_resent() {
    let b = bench(&UID, true, Some(NEW));
    b.node.lock().unwrap().faults = vec![
        CanFault::DropHostFrame(3),
        CanFault::CorruptHostFrame(40),
        CanFault::DropReplyFrame(9),
        CanFault::DropHostFrame(300),
    ];
    let mut e = CanEnv::new(b);
    let r = run_req(&mut e, "vcan-test2", Request::default());
    assert!(r.is_ok(), "{r:?}\n{:#?}", e.log);
    assert!(written(&e));
    assert!(e.said("resends"), "{:#?}", e.log);
}

/// Erase stalls on CAN: the node loses what is sent while it erases and
/// answers late; the client's resends carry the session through 4 s
/// stalls (here at every 2 KiB page holding the old image).
#[test]
fn erase_stalls_on_can_are_waited_out() {
    let b = bench(&UID, true, Some(NEW));
    {
        let mut n = b.node.lock().unwrap();
        n.clock = Some(b.clock.clone());
        n.dev.erase_stall = Some((2048, Duration::from_secs(4)));
    }
    let mut e = CanEnv::new(b);
    let r = run_req(&mut e, "vcan-test9", Request::default());
    assert!(r.is_ok(), "{r:?}\n{:#?}", e.log);
    assert!(written(&e));
    let n = e.b.node.lock().unwrap();
    assert_eq!(n.dev.stalls, 2, "both pages of the old image");
    assert_eq!(n.dev.reerased, 0);
    assert!(n.lost_while_busy > 0);
}

/// The board's Katapult has another UUID than its chip id gives: nothing
/// answers under the computed one, nothing is written anywhere.
#[test]
fn node_never_appears_under_the_uuid() {
    let b = bench(&UID, true, Some(NEW));
    b.node.lock().unwrap().uuid = [0xde, 0xad, 0, 0, 0, 1];
    let mut e = CanEnv::new(b);
    let r = run_req(&mut e, "vcan-test3", Request::default()).unwrap_err();
    assert_eq!(r.kind, ExitKind::Failed);
    assert!(
        r.message.to_string().contains("no answer on vcan-test3"),
        "{}",
        r.message
    );
    assert!(
        r.message.to_string().contains("dead00000001"),
        "the nodes seen are listed: {}",
        r.message
    );
    // The old bit-rate hint survives (finding 4).
    assert!(r.message.to_string().contains("bit rate"), "{}", r.message);
    let n = e.b.node.lock().unwrap();
    assert!(n.dev.commands.is_empty() && n.node.is_none());
}

/// A chip without a unique id (uid_hash 0): the UUID is not known; refused
/// before the reset, naming --katapult-uuid.
#[test]
fn no_chip_id_is_refused() {
    let mut e = CanEnv::new(bench(&[], true, Some(NEW)));
    let r = run_req(&mut e, "vcan-test4", Request::default()).unwrap_err();
    assert_eq!(r.kind, ExitKind::Refused);
    assert!(
        r.message.to_string().contains("uid_hash 0")
            && r.message.to_string().contains("--katapult-uuid"),
        "{}",
        r.message
    );
    assert!(!e.b.devices.lock().unwrap()[0].is_finished(), "not reset");
}

/// Not on the bus under its id: refused, the waiting Katapult nodes listed
/// as the way out.
#[test]
fn not_found_lists_waiting_nodes() {
    let mut b = bench(&UID, false, Some(NEW));
    b.other([3, 3, 3, 3, 3, 3], None);
    let mut e = CanEnv::new(b);
    let r = run_req(&mut e, "vcan-test5", Request::default()).unwrap_err();
    assert_eq!(r.kind, ExitKind::Refused);
    assert!(
        r.message.to_string().contains("no Kiseki device `tool`"),
        "{}",
        r.message
    );
    assert!(
        r.message.to_string().contains("--katapult-uuid"),
        "{}",
        r.message
    );
    assert!(
        r.message.to_string().contains(&uuid_hex(&uuid()))
            && r.message.to_string().contains("030303030303"),
        "{}",
        r.message
    );
    assert!(e.b.node.lock().unwrap().dev.commands.is_empty());
}

/// A signal between blocks: exit 3 naming --katapult-uuid; the rerun with
/// it (the node still holds id 128) finishes the job.
#[test]
fn interrupted_then_rerun_by_uuid() {
    let mut e = CanEnv::new(bench(&UID, true, Some(NEW)));
    e.interrupt_after_blocks = Some(10);
    let r = run_req(&mut e, "vcan-test6", Request::default()).unwrap_err();
    assert_eq!(r.kind, ExitKind::InBootloader, "{}", r.message);
    let hex = uuid_hex(&uuid());
    assert!(
        r.message
            .to_string()
            .contains(&format!("--katapult-uuid {hex}")),
        "{}",
        r.message
    );
    assert!(!e.b.node.lock().unwrap().dev.completed);
    e.interrupt_after_blocks = None;
    let r = run_req(
        &mut e,
        "vcan-test6",
        Request {
            katapult_uuid: Some(uuid()),
            yes: true,
            ..Request::default()
        },
    );
    assert!(r.is_ok(), "{r:?}\n{:#?}", e.log);
    assert!(written(&e));
}

/// A board already in Katapult, by --katapult-uuid: the shared rule for an
/// unchecked identity (confirm.rs).
#[test]
fn katapult_uuid_confirmation_rule() {
    let by_uuid = Request {
        katapult_uuid: Some(uuid()),
        ..Request::default()
    };
    // No terminal, no --yes: refused, nothing sent.
    let mut e = CanEnv::new(bench(&UID, false, Some(NEW)));
    let r = run_req(&mut e, "vcan-test7", by_uuid.clone()).unwrap_err();
    assert_eq!(r.kind, ExitKind::Refused);
    assert!(
        r.message
            .to_string()
            .contains(&format!("--katapult-uuid {} --yes", uuid_hex(&uuid()))),
        "{}",
        r.message
    );
    assert!(e.b.node.lock().unwrap().dev.commands.is_empty());
    assert!(e.said("Writing image directly"));
    // Owner's choice (K-733): no separate identity notice on this path.
    assert!(!e.said("Identity not checked"));
    // A terminal: asked; "no" refuses, nothing sent.
    e.interactive = true;
    e.answer = false;
    let r = run_req(&mut e, "vcan-test7", by_uuid.clone()).unwrap_err();
    assert_eq!(r.kind, ExitKind::Refused);
    assert_eq!(e.asked, 1);
    assert!(e.b.node.lock().unwrap().dev.commands.is_empty());
    // A terminal and "yes": written.
    e.answer = true;
    let r = run_req(&mut e, "vcan-test7", by_uuid.clone());
    assert!(r.is_ok(), "{r:?}\n{:#?}", e.log);
    assert!(written(&e));
    // The flag and --yes, no terminal: no question.
    let mut e = CanEnv::new(bench(&UID, false, Some(NEW)));
    let r = run_req(
        &mut e,
        "vcan-test8",
        Request {
            yes: true,
            ..by_uuid
        },
    );
    assert!(r.is_ok(), "{r:?}\n{:#?}", e.log);
    assert_eq!(e.asked, 0);
}

/// --katapult-uuid naming a node that is not there: refused, nothing
/// written anywhere.
#[test]
fn katapult_uuid_without_a_node() {
    let mut b = bench(&UID, false, Some(NEW));
    let other = b.other([4, 4, 4, 4, 4, 4], None);
    let mut e = CanEnv::new(b);
    let r = run_req(
        &mut e,
        "vcan-test9",
        Request {
            katapult_uuid: Some([5, 5, 5, 5, 5, 5]),
            yes: true,
            ..Request::default()
        },
    )
    .unwrap_err();
    assert_eq!(r.kind, ExitKind::Refused, "{}", r.message);
    assert!(
        r.message
            .to_string()
            .contains("Katapult UUID 050505050505: no answer"),
        "{}",
        r.message
    );
    assert!(other.lock().unwrap().dev.commands.is_empty());
    assert!(e.b.node.lock().unwrap().dev.commands.is_empty());
}

/// The image is for USB while the board runs a CAN image (K-622): refused
/// before anything is sent beyond reads, naming --allow-link-change; with
/// it, a warning and the flash.
#[test]
fn another_link_kind_is_refused_without_the_flag() {
    let usb = 0x0078_0884_600d_0002;
    let mut e = CanEnv::new(bench(&UID, true, Some(usb)));
    let t = Target {
        build_hash: usb,
        ..target("vcan-test30")
    };
    let r = run_target(&mut e, t.clone(), Request::default()).unwrap_err();
    assert_eq!(r.kind, ExitKind::Refused);
    assert!(
        r.message.to_string().contains("the link kind differs")
            && r.message.to_string().contains("--allow-link-change"),
        "{}",
        r.message
    );
    assert!(e.b.node.lock().unwrap().dev.commands.is_empty());
    let mut e = CanEnv::new(bench(&UID, true, Some(usb)));
    let r = run_target(
        &mut e,
        Target {
            can_interface: Some("vcan-test31".into()),
            ..t
        },
        Request {
            allow_link_change: true,
            ..Request::default()
        },
    );
    assert!(r.is_ok(), "{r:?}");
    assert!(e.said("warning: the link kind differs"));
}

/// The new image comes back with another build hash: a failure (exit 1).
#[test]
fn wrong_hash_after_is_a_failure() {
    let mut e = CanEnv::new(bench(&UID, true, Some(0x1234)));
    let r = run_req(&mut e, "vcan-test10", Request::default()).unwrap_err();
    assert_eq!(r.kind, ExitKind::Failed);
    assert!(
        r.message.to_string().contains("came back as `tool`"),
        "{}",
        r.message
    );
}

/// Never comes back after COMPLETE: a failure naming --katapult-uuid.
#[test]
fn never_comes_back() {
    let mut e = CanEnv::new(bench(&UID, true, None));
    let r = run_req(&mut e, "vcan-test11", Request::default()).unwrap_err();
    assert_eq!(r.kind, ExitKind::Failed);
    assert!(
        r.message.to_string().contains("did not come back")
            && r.message.to_string().contains("--katapult-uuid"),
        "{}",
        r.message
    );
    assert!(written(&e));
}

/// A signal while waiting for the node after the bootloader request: the
/// board may be in Katapult, so exit 3 naming the computed UUID (finding 1).
#[test]
fn interrupted_while_waiting_names_uuid() {
    let b = bench(&UID, true, Some(NEW));
    b.node.lock().unwrap().uuid = [9, 9, 9, 9, 9, 9];
    let mut e = CanEnv::new(b);
    e.interrupt_after_reset = true;
    let r = run_req(&mut e, "vcan-test12", Request::default()).unwrap_err();
    assert_eq!(r.kind, ExitKind::InBootloader, "{}", r.message);
    assert!(
        r.message
            .to_string()
            .contains(&format!("--katapult-uuid {}", uuid_hex(&uuid()))),
        "{}",
        r.message
    );
}

/// The wait times out with another Katapult UUID on the bus: the message
/// gives the rerun with the computed UUID, and lists the one seen (finding 2).
#[test]
fn wait_timeout_names_computed_uuid() {
    let b = bench(&UID, true, Some(NEW));
    b.node.lock().unwrap().uuid = [9, 9, 9, 9, 9, 9];
    let mut e = CanEnv::new(b);
    let r = run_req(&mut e, "vcan-test13", Request::default()).unwrap_err();
    assert_eq!(r.kind, ExitKind::Failed, "{}", r.message);
    assert!(
        r.message
            .to_string()
            .contains(&format!("--katapult-uuid {}", uuid_hex(&uuid()))),
        "{}",
        r.message
    );
    assert!(
        r.message.to_string().contains("090909090909"),
        "{}",
        r.message
    );
}

/// `ks-fw flash --elf` on CAN: the prebuilt image's identity is
/// checked before the bus is touched; a matching one flashes as usual.
fn run_prebuilt(e: &mut CanEnv) -> Result<String, Failure> {
    kiseki_link::owner::private_lock_dir_for_tests();
    let mut p = plan(
        Target {
            prebuilt: true,
            bridge: None,
            ..target("vcan-test0")
        },
        Request::default(),
    )?;
    p.timeouts.come_back = Duration::from_secs(3);
    p.timeouts.bootloader = Duration::from_secs(3);
    flash(&p, e)
}

/// K-475 on CAN: the image written carries an image id and the board
/// comes back with the right id and build hash but no image id (the
/// simulated board here, as firmware older than the field): the come-back
/// check fails, after the write.
#[test]
fn image_id_is_checked_at_the_can_come_back() {
    let mut e = CanEnv::new(bench(&UID, true, Some(NEW)));
    let mut code = image();
    code.resize(code.len().max(28), 0x5a);
    e.elf = crate::image::tests::stamped_firmware_elf(START, &code, NEW);
    let want = crate::image::image_id(&e.elf).unwrap().unwrap();
    let r = run_prebuilt(&mut e).unwrap_err();
    assert_eq!(r.kind, ExitKind::Failed);
    assert!(
        r.message
            .to_string()
            .contains(&format!("came back with image id none, not {want}")),
        "{}",
        r.message
    );
    assert!(e.b.node.lock().unwrap().dev.completed, "written first");
}

/// K-475 with K-505 on CAN: the board comes back under the new id with
/// this run's build hash but another schema (a tool built from other
/// sources than the image). The image id decides: the id written is a
/// success with a notice; another id is the image-id failure; an image
/// without an id keeps K-505's "cannot check it".
#[test]
fn another_schema_at_the_can_come_back_is_decided_by_the_image_id() {
    let mut code = image();
    code.resize(code.len().max(28), 0x5a);
    let stamped = crate::image::tests::stamped_firmware_elf(START, &code, NEW);
    let want = crate::image::image_id(&stamped).unwrap().unwrap();
    let other = kiseki_proto::ImageId::from_u32(want.get() ^ 1);
    let on = |image_id: kiseki_proto::ImageId, elf: &[u8]| {
        let mut e = CanEnv::new(bench_with(&UID, true, Some(NEW), false, false, move |c| {
            c.resources.schema_hash = kiseki_proto::SCHEMA_HASH ^ 1;
            c.resources.image_id = image_id;
        }));
        e.elf = elf.to_vec();
        let r = run_prebuilt(&mut e);
        (r, e)
    };
    // The image written: a success, with a notice on the schema.
    let (r, e) = on(want, &stamped);
    assert!(
        r.as_ref().is_ok_and(|m| m.contains("ready as 'tool'")),
        "{r:?}\n{:#?}",
        e.log
    );
    assert!(
        e.log.iter().any(
            |l| l.contains("came back with the image id of the image written")
                && l.contains("not this tool's")
        ),
        "{:#?}",
        e.log
    );
    // Other code: the image-id failure, not "most likely written".
    let (r, _) = on(other, &stamped);
    let m = r.unwrap_err();
    assert_eq!(m.kind, ExitKind::Failed);
    let m = m.message.to_string();
    assert!(
        m.contains(&format!("came back with image id {other}, not {want}"))
            && !m.contains("most likely written"),
        "{m}"
    );
    // No image id in the image: K-505's message.
    let (r, _) = on(
        other,
        &crate::image::tests::firmware_elf(START, &image(), NEW),
    );
    let m = r.unwrap_err();
    assert_eq!(m.kind, ExitKind::Failed);
    let m = m.message.to_string();
    assert!(
        m.contains("but on schema") && m.contains("most likely written"),
        "{m}"
    );
}

#[test]
fn prebuilt_image_flashes_by_the_computed_uuid() {
    let mut e = CanEnv::new(bench(&UID, true, Some(NEW)));
    e.elf = crate::image::tests::firmware_elf(START, &image(), NEW);
    let r = run_prebuilt(&mut e);
    assert!(
        r.as_ref().is_ok_and(|m| m.contains("ready as 'tool'")),
        "{r:?}\n{:#?}",
        e.log
    );
    let mut want = image();
    want[16..24].copy_from_slice(&NEW.to_le_bytes());
    let n = e.b.node.lock().unwrap();
    assert_eq!(n.dev.image(want.len()), want.as_slice());
    assert!(n.dev.completed);
}

#[test]
fn prebuilt_image_of_another_device_is_refused_before_the_bus() {
    // The `main` image (another hash) given for the `tool` device.
    let mut e = CanEnv::new(bench(&UID, true, Some(NEW)));
    // The SKR's word (another board, flash size and link kind).
    let main = 0x015c_0944_0bad_0001;
    e.elf = crate::image::tests::firmware_elf(START, &image(), main);
    let err = run_prebuilt(&mut e).unwrap_err();
    assert_eq!(err.kind, ExitKind::Refused);
    assert!(
        err.message.to_string().contains("0x015c09440bad0001"),
        "{err}"
    );
    assert!(
        err.message.to_string().contains("0x00780885600d0002"),
        "{err}"
    );
    assert!(
        err.message.to_string().contains("--force-firmware-change"),
        "{err}"
    );
    assert!(err.message.to_string().contains("device `tool`"), "{err}");
    assert!(e.log.is_empty(), "{:#?}", e.log);
    let n = e.b.node.lock().unwrap();
    assert!(n.dev.commands.is_empty());
    drop(n);
    // The Kiseki device was never reset: it is still on the bus.
    assert!(
        !e.b.devices.lock().unwrap().first().unwrap().is_finished(),
        "the device was reset"
    );
}

/// The image file replaced after the check: read once, the checked bytes
/// are what the CAN bootloader receives (review of ksk-uxyw, finding 1).
#[test]
fn prebuilt_image_replaced_after_the_check_is_not_what_is_written() {
    let mut e = CanEnv::new(bench(&UID, true, Some(NEW)));
    e.elf = crate::image::tests::firmware_elf(START, &image(), NEW);
    let other: Vec<u8> = image().iter().map(|b| b ^ 0x5a).collect();
    e.elf_later = Some(crate::image::tests::firmware_elf(START, &other, NEW));
    let r = run_prebuilt(&mut e);
    assert!(r.is_ok(), "{r:?}");
    assert_eq!(e.reads.get(), 1);
    let mut want = image();
    want[16..24].copy_from_slice(&NEW.to_le_bytes());
    let n = e.b.node.lock().unwrap();
    assert_eq!(n.dev.image(want.len()), want.as_slice());
}

/// The chip suffix of [`UID`]'s board, as text.
fn uid_suffix() -> String {
    String::from_utf8(
        kiseki_proto::identity::chip_suffix(uid_hash(&UID))
            .unwrap()
            .to_vec(),
    )
    .unwrap()
}

fn suffixed_target(iface: &str, id: &str, previous: Option<&str>) -> Target {
    Target {
        id: Some(id.into()),
        previous_id: previous.map(str::to_string),
        chip_suffix: true,
        ..target(iface)
    }
}

/// A chip-suffixed image (ksk-mxnz): the board running it under its full id
/// is flashed and comes back under the same full id.
#[test]
fn chip_suffixed_image_comes_back_under_the_full_id() {
    let id = format!("tool-{}", uid_suffix());
    let mut e = CanEnv::new(bench_suffix(&UID, true, Some(NEW), true, true));
    let r = run_target(
        &mut e,
        suffixed_target("vcan-test20", &id, None),
        Request::default(),
    );
    assert!(
        r.as_ref()
            .is_ok_and(|m| m.contains(&format!("ready as '{id}'"))),
        "{r:?}\n{:#?}",
        e.log
    );
    assert!(written(&e));
}

/// The board found (here under its previous, plain id) has a chip whose
/// suffix is not the config's: the wrong board, refused before the reset.
#[test]
fn chip_suffix_of_another_board_is_refused_before_anything_is_touched() {
    let mut e = CanEnv::new(bench_suffix(&UID, true, Some(NEW), false, true));
    let wrong = if uid_suffix() == "0000" {
        "ffff"
    } else {
        "0000"
    };
    let r = run_target(
        &mut e,
        suffixed_target("vcan-test21", &format!("tool-{wrong}"), Some("tool")),
        Request::default(),
    )
    .unwrap_err();
    assert_eq!(r.kind, ExitKind::Refused, "{}", r.message);
    assert!(
        r.message
            .to_string()
            .contains("wrong board for device `tool`"),
        "{}",
        r.message
    );
    assert!(
        r.message
            .to_string()
            .contains(&format!("would come back as `tool-{}`", uid_suffix())),
        "{}",
        r.message
    );
    assert!(e.b.node.lock().unwrap().dev.commands.is_empty());
    // The Kiseki device was not reset.
    assert!(!e.b.devices.lock().unwrap()[0].is_finished());
}

/// `--katapult-uuid` gives the chip suffix before anything is touched: a
/// UUID whose first 4 hex digits are not the config's suffix is refused at
/// the plan; the matching one is planned and `--dry-run` shows the id.
#[test]
fn katapult_uuid_must_give_the_configured_chip_suffix() {
    let uuid = [0x1c, 0x5d, 0x71, 0xff, 0xfc, 0xd7];
    let req = Request {
        katapult_uuid: Some(uuid),
        yes: true,
        ..Request::default()
    };
    let p = plan(
        suffixed_target("vcan-test22", "trident-ebb36-1c5d", None),
        req.clone(),
    )
    .unwrap();
    let text = p.describe();
    assert!(
        text.contains("--katapult-uuid 1c5d71fffcd7: comes back as `trident-ebb36-1c5d`"),
        "{text}"
    );
    assert!(text.contains("prefix `trident-ebb36`"), "{text}");
    let r = plan(
        suffixed_target("vcan-test22", "trident-ebb36-7572", None),
        req,
    )
    .unwrap_err();
    assert_eq!(r.kind, ExitKind::Refused, "{}", r.message);
    assert!(
        r.message
            .to_string()
            .contains("--katapult-uuid 1c5d71fffcd7")
            && r.message
                .to_string()
                .contains("would come back as `trident-ebb36-1c5d`, not `trident-ebb36-7572`"),
        "{}",
        r.message
    );
}

/// K-735: the pre-check on CAN brings the bus up, reads the chip id and
/// queries Katapult, then stops: no bootloader request, nothing written;
/// the flash after it runs as before. A board named by --katapult-uuid is
/// not pre-checked.
#[test]
fn precheck_on_can_stops_before_the_bootloader_request() {
    kiseki_link::owner::private_lock_dir_for_tests();
    let mut e = CanEnv::new(bench(&UID, true, Some(NEW)));
    let p = plan(target("vcan-test0"), Request::default()).unwrap();
    let r = crate::precheck(&p, &mut e).unwrap();
    assert!(
        r.contains("checks passed, nothing written"),
        "{r}\n{:#?}",
        e.log
    );
    assert!(!written(&e));
    assert!(
        e.b.node.lock().unwrap().dev.commands.is_empty(),
        "no Katapult command"
    );
    let by_uuid = Request {
        katapult_uuid: Some(uuid()),
        yes: true,
        ..Request::default()
    };
    let p = plan(target("vcan-test0"), by_uuid).unwrap();
    let err = crate::precheck(&p, &mut e).unwrap_err();
    assert!(err.message.to_string().contains("flashed alone"), "{err}");
    let r = run_req(&mut e, "vcan-test0", Request::default());
    assert!(
        r.as_ref().is_ok_and(|m| m.contains("ready as 'tool'")),
        "{r:?}"
    );
    assert!(written(&e));
}

/// K-776: a signal counted before this flow (an earlier tool of the run)
/// stops Katapult on CAN before the bootloader request: the Kiseki device
/// stays on the bus and no block is sent, even with --yes.
#[test]
fn an_interrupt_before_the_confirmation_stops_before_the_bootloader_request() {
    let mut e = CanEnv::new(bench(&UID, true, Some(NEW)));
    e.interrupt_after_blocks = Some(0);
    let r = run_req(
        &mut e,
        "vcan-test-k776",
        Request {
            yes: true,
            ..Request::default()
        },
    )
    .unwrap_err();
    assert_eq!(r.kind, ExitKind::Refused, "{}", r.message);
    assert!(
        r.message.to_string().starts_with("interrupted: "),
        "{}",
        r.message
    );
    assert!(
        !e.b.devices.lock().unwrap().first().unwrap().is_finished(),
        "the board left the bus"
    );
    assert!(e.b.node.lock().unwrap().dev.block_addrs.is_empty());
}

/// K-924: the running image is on another schema.
fn other_schema(c: &mut SimConfig) {
    c.resources.schema_hash = kiseki_proto::SCHEMA_HASH ^ 1;
}

/// K-924: on another schema and older than the chip-id message (the
/// toolhead's image of 2026-12-14, schema 0xf6348b29eae09b93).
fn older_than_chip_id(c: &mut SimConfig) {
    other_schema(c);
    c.resources.chip_id = false;
}

fn accept_unknown() -> Request {
    Request {
        accept_unknown_state: true,
        ..Request::default()
    }
}

/// K-924, decisions 2a and 3: an image on another schema answers the
/// frozen chip id; without a terminal and --accept-unknown-state the
/// unknown state is refused before anything is reset; accepted, the board
/// is reset by the frozen request and flashed by the UUID its chip id
/// gives, with another node waiting on the bus left alone.
#[test]
fn another_schema_is_flashed_by_the_frozen_chip_id() {
    let mut e = CanEnv::new(bench_full(
        &UID,
        true,
        Some(NEW),
        false,
        false,
        other_schema,
        |_| {},
    ));
    let r = run_req(&mut e, "vcan-test40", Request::default()).unwrap_err();
    assert_eq!(r.kind, ExitKind::Refused, "{}", r.message);
    assert!(
        r.message.to_string().contains("state unknown")
            && r.message.to_string().contains("--accept-unknown-state"),
        "{}",
        r.message
    );
    assert!(!e.b.devices.lock().unwrap()[0].is_finished(), "not reset");
    let mut b = bench_full(&UID, true, Some(NEW), false, false, other_schema, |_| {});
    let waiting = b.other([1, 1, 1, 1, 1, 1], None);
    let mut e = CanEnv::new(b);
    let r = run_req(&mut e, "vcan-test41", accept_unknown());
    assert!(
        r.as_ref().is_ok_and(|m| m.contains("ready as 'tool'")),
        "{r:?}\n{:#?}",
        e.log
    );
    assert!(written(&e));
    assert!(e.said(&format!("Found Katapult node {}", uuid_hex(&uuid()))));
    assert!(!e.said("no chip-id message"), "{:#?}", e.log);
    assert!(waiting.lock().unwrap().dev.commands.is_empty());
}

/// K-924, decision 2b (the toolhead's case) with an id that has no chip
/// suffix (user decision 2026-12-16): nothing can check the one new node,
/// so the user is asked on a terminal whether its UUID is the board, a
/// question --yes and --accept-unknown-state do not answer. Without a
/// terminal it is refused before the reset. Other nodes waiting before are
/// left alone.
#[test]
fn an_image_without_the_chip_id_is_flashed_as_the_one_new_node() {
    let both = Request {
        yes: true,
        accept_unknown_state: true,
        ..Request::default()
    };
    // No terminal: refused before the reset, whatever the flags.
    let mut b = bench_full(
        &UID,
        true,
        Some(NEW),
        false,
        false,
        older_than_chip_id,
        |_| {},
    );
    let waiting = b.other([1, 1, 1, 1, 1, 1], None);
    let mut e = CanEnv::new(b);
    let r = run_req(&mut e, "vcan-test42", both.clone()).unwrap_err();
    assert_eq!(r.kind, ExitKind::Refused, "{}", r.message);
    let m = r.message.to_string();
    assert!(
        m.contains("no terminal")
            && m.contains("--katapult-uuid")
            && m.contains("ks-device --can vcan-test42 --id tool bootloader")
            && m.contains("010101010101"),
        "{m}"
    );
    assert!(!e.b.devices.lock().unwrap()[0].is_finished(), "not reset");
    assert!(waiting.lock().unwrap().dev.commands.is_empty());
    // On a terminal, with --yes: asked about the node's UUID, then written.
    let mut b = bench_full(
        &UID,
        true,
        Some(NEW),
        false,
        false,
        older_than_chip_id,
        |_| {},
    );
    let waiting = b.other([1, 1, 1, 1, 1, 1], None);
    b.stranger();
    let mut e = CanEnv::new(b);
    e.interactive = true;
    let r = run_req(&mut e, "vcan-test48", both);
    assert!(
        r.as_ref().is_ok_and(|m| m.contains("ready as 'tool'")),
        "{r:?}\n{:#?}",
        e.log
    );
    assert!(written(&e));
    assert!(e.said("no chip-id message"), "{:#?}", e.log);
    assert!(
        e.said(&format!("? Is Katapult node {} tool?", uuid_hex(&uuid()))),
        "{:#?}",
        e.log
    );
    let w = waiting.lock().unwrap();
    assert!(w.dev.commands.is_empty() && w.node.is_none());
}

/// Review finding 1 (K-924): the board's own Katapult node does not show
/// as new (here it answers under a UUID that already waited) and a second
/// board of the same MCU resets into Katapult in the same window. With an
/// id without a chip suffix that second board must not be written
/// unasked: refused before the reset without a terminal; on a terminal
/// its UUID is shown and answering no writes nothing.
#[test]
fn another_board_new_after_the_reset_is_not_written_unasked() {
    let mut b = bench_full(
        &UID,
        true,
        Some(NEW),
        false,
        false,
        older_than_chip_id,
        |_| {},
    );
    b.node.lock().unwrap().uuid = [1, 1, 1, 1, 1, 1];
    let _waiting = b.other([1, 1, 1, 1, 1, 1], None);
    let y = b.resets_too([7, 7, 7, 7, 7, 7]);
    let mut e = CanEnv::new(b);
    let r = run_req(&mut e, "vcan-test90", accept_unknown()).unwrap_err();
    assert_eq!(r.kind, ExitKind::Refused, "{}", r.message);
    assert!(!e.b.devices.lock().unwrap()[0].is_finished(), "not reset");
    assert!(!e.said("writing"), "{:#?}", e.log);
    assert!(y.lock().unwrap().dev.commands.is_empty());

    let mut b = bench_full(
        &UID,
        true,
        Some(NEW),
        false,
        false,
        older_than_chip_id,
        |_| {},
    );
    b.node.lock().unwrap().uuid = [1, 1, 1, 1, 1, 1];
    let _waiting = b.other([1, 1, 1, 1, 1, 1], None);
    let y = b.resets_too([7, 7, 7, 7, 7, 7]);
    let mut e = CanEnv::new(b);
    e.interactive = true;
    e.deny = Some("070707070707");
    let r = run_req(&mut e, "vcan-test92", accept_unknown()).unwrap_err();
    assert_eq!(r.kind, ExitKind::InBootloader, "{}", r.message);
    let m = r.message.to_string();
    assert!(
        m.contains("nothing was written") && m.contains("--katapult-uuid"),
        "{m}"
    );
    assert!(
        e.said("? Is Katapult node 070707070707 tool?"),
        "{:#?}",
        e.log
    );
    assert!(!e.said("writing"), "{:#?}", e.log);
    assert!(y.lock().unwrap().dev.commands.is_empty());
}

/// Review finding 2 (K-924): a node that enters Katapult while the
/// unknown-state question waits on the terminal is not new: the nodes
/// before the request are taken after the question.
#[test]
fn a_node_appearing_during_the_question_is_not_new() {
    let mut b = bench_full(
        &UID,
        true,
        Some(NEW),
        false,
        false,
        older_than_chip_id,
        |_| {},
    );
    b.node.lock().unwrap().uuid = [1, 1, 1, 1, 1, 1];
    let _waiting = b.other([1, 1, 1, 1, 1, 1], None);
    let mut k = CanKatapult::new([7, 7, 7, 7, 7, 7], ebb_katapult(&[0x77; 256]));
    k.present = false;
    let y: SharedNode = Arc::new(Mutex::new(k));
    b._ends.push(attach(&b.bus, y.clone(), None));
    let mut e = CanEnv::new(b);
    e.interactive = true;
    e.on_confirm = Some(y.clone());
    let r = run_req(&mut e, "vcan-test91", Request::default()).unwrap_err();
    assert_eq!(r.kind, ExitKind::Failed, "{}\n{:#?}", r.message, e.log);
    assert!(
        r.message.to_string().contains("no new Katapult node"),
        "{}",
        r.message
    );
    assert!(!e.said("writing"), "{:#?}", e.log);
    let y = y.lock().unwrap();
    assert!(y.dev.commands.is_empty() && y.dev.block_addrs.is_empty());
}

/// Review finding 3 (K-924): an id that only looks chip-suffixed
/// (`tool-cafe` in a config with `id-suffix` off) is no suffix: the new
/// node is not checked against `cafe` (which would leave the board in
/// Katapult) but asked about.
#[test]
fn a_chosen_id_that_looks_suffixed_is_no_chip_suffix() {
    let named = |c: &mut SimConfig| c.device_id = DeviceId::new("tool-cafe").unwrap();
    let mut e = CanEnv::new(bench_full(
        &UID,
        true,
        Some(NEW),
        false,
        false,
        move |c| {
            older_than_chip_id(c);
            named(c);
        },
        named,
    ));
    e.interactive = true;
    let t = Target {
        id: Some("tool-cafe".into()),
        ..target("vcan-test93")
    };
    let r = run_target(&mut e, t, accept_unknown());
    assert!(
        r.as_ref().is_ok_and(|m| m.contains("ready as 'tool-cafe'")),
        "{r:?}\n{:#?}",
        e.log
    );
    assert!(e.said(&format!("? Is Katapult node {}", uuid_hex(&uuid()))));
    assert!(!e.said("starting with cafe"), "{:#?}", e.log);
}

/// Review finding 5 (K-924): an image older than the bootloader request
/// (2026-12-03, no 0x1e) on CAN: refused once it answers the unknown-key
/// error, nothing reset, the help names --katapult-uuid.
#[test]
fn an_image_older_than_the_request_is_refused_on_can() {
    let mut e = CanEnv::new(bench_full(
        &UID,
        true,
        Some(NEW),
        false,
        false,
        |c| {
            older_than_chip_id(c);
            c.resources.bootloader_request = false;
        },
        |_| {},
    ));
    e.interactive = true;
    let r = run_req(&mut e, "vcan-test94", accept_unknown()).unwrap_err();
    assert_eq!(r.kind, ExitKind::Refused, "{}", r.message);
    let m = r.message.to_string();
    assert!(
        m.contains("does not know the bootloader request") && m.contains("--katapult-uuid"),
        "{m}"
    );
    assert!(!e.b.devices.lock().unwrap()[0].is_finished(), "not reset");
    assert!(e.b.node.lock().unwrap().dev.commands.is_empty());
}

/// Decision 2b with a chip-suffixed running id: the new node's UUID must
/// start with the suffix; the board comes back under the same full id.
#[test]
fn an_image_without_the_chip_id_is_checked_against_its_chip_suffix() {
    let id = format!("tool-{}", uid_suffix());
    let mut e = CanEnv::new(bench_full(
        &UID,
        true,
        Some(NEW),
        true,
        true,
        older_than_chip_id,
        |_| {},
    ));
    let r = run_target(
        &mut e,
        suffixed_target("vcan-test43", &id, None),
        accept_unknown(),
    );
    assert!(
        r.as_ref()
            .is_ok_and(|m| m.contains(&format!("ready as '{id}'"))),
        "{r:?}\n{:#?}",
        e.log
    );
    assert!(
        e.said(&format!("its UUID starting with {}", uid_suffix())),
        "{:#?}",
        e.log
    );
    // The one new node has another suffix than the running id: not the
    // board, nothing written; the board waits in Katapult (exit 3) and the
    // help names --katapult-uuid with the nodes listed.
    let b = bench_full(
        &UID,
        true,
        Some(NEW),
        true,
        true,
        older_than_chip_id,
        |_| {},
    );
    let wrong = if uid_suffix().starts_with('0') {
        [0xff, 0xff, 1, 2, 3, 4]
    } else {
        [0, 0, 1, 2, 3, 4]
    };
    b.node.lock().unwrap().uuid = wrong;
    let mut e = CanEnv::new(b);
    let r = run_target(
        &mut e,
        suffixed_target("vcan-test44", &id, None),
        accept_unknown(),
    )
    .unwrap_err();
    assert_eq!(r.kind, ExitKind::InBootloader, "{}", r.message);
    let m = r.message.to_string();
    assert!(
        m.contains("does not start with the chip suffix")
            && m.contains("--katapult-uuid")
            && m.contains(&uuid_hex(&wrong)),
        "{m}"
    );
    assert!(!m.contains("double reset"), "{m}");
    assert!(e.b.node.lock().unwrap().dev.commands.is_empty());
}

/// Decision 2b: two nodes new after the request cannot be told apart:
/// nothing is written to either; the help names --katapult-uuid and lists
/// them.
#[test]
fn two_new_nodes_are_not_guessed() {
    let mut b = bench_full(
        &UID,
        true,
        Some(NEW),
        false,
        false,
        older_than_chip_id,
        |_| {},
    );
    let second = b.resets_too([7, 7, 7, 7, 7, 7]);
    let mut e = CanEnv::new(b);
    e.interactive = true;
    let r = run_req(&mut e, "vcan-test45", accept_unknown()).unwrap_err();
    assert_eq!(r.kind, ExitKind::InBootloader, "{}", r.message);
    let m = r.message.to_string();
    assert!(
        m.contains("2 new Katapult nodes")
            && m.contains("070707070707")
            && m.contains(&uuid_hex(&uuid()))
            && m.contains("--katapult-uuid"),
        "{m}"
    );
    assert!(!e.said("? Is Katapult node"), "{:#?}", e.log);
    assert!(e.b.node.lock().unwrap().dev.commands.is_empty());
    assert!(second.lock().unwrap().dev.commands.is_empty());
}

/// Decision 2b: no node is new (here the board's Katapult answers under a
/// UUID that was already waiting): a failure, nothing written, the
/// waiting nodes listed beside --katapult-uuid.
#[test]
fn no_new_node_is_a_failure_naming_katapult_uuid() {
    let mut b = bench_full(
        &UID,
        true,
        Some(NEW),
        false,
        false,
        older_than_chip_id,
        |_| {},
    );
    b.node.lock().unwrap().uuid = [1, 1, 1, 1, 1, 1];
    let waiting = b.other([1, 1, 1, 1, 1, 1], None);
    let mut e = CanEnv::new(b);
    e.interactive = true;
    let r = run_req(&mut e, "vcan-test46", accept_unknown()).unwrap_err();
    assert_eq!(r.kind, ExitKind::Failed, "{}", r.message);
    let m = r.message.to_string();
    assert!(
        m.contains("no new Katapult node")
            && m.contains("--katapult-uuid")
            && m.contains("010101010101"),
        "{m}"
    );
    assert!(waiting.lock().unwrap().dev.commands.is_empty());
    assert!(e.b.node.lock().unwrap().dev.commands.is_empty());
}

/// The pre-check on another schema without the chip id stops before the
/// bootloader request: the board stays on the bus. With an id without a
/// chip suffix it needs a terminal (the node question); without one it is
/// refused as the flash would be.
#[test]
fn precheck_on_an_image_without_the_chip_id_stops_before_the_request() {
    kiseki_link::owner::private_lock_dir_for_tests();
    for interactive in [true, false] {
        let mut e = CanEnv::new(bench_full(
            &UID,
            true,
            Some(NEW),
            false,
            false,
            older_than_chip_id,
            |_| {},
        ));
        e.interactive = interactive;
        let p = plan(target("vcan-test47"), accept_unknown()).unwrap();
        let r = crate::precheck(&p, &mut e);
        if interactive {
            let r = r.unwrap();
            assert!(r.contains("checks passed, nothing written"), "{r}");
        } else {
            let r = r.unwrap_err();
            assert!(
                r.message.to_string().contains("--katapult-uuid"),
                "{}",
                r.message
            );
        }
        assert!(!e.b.devices.lock().unwrap()[0].is_finished());
        assert_eq!(e.asked, 0);
    }
}

// A board running another firmware (Klipper), K-925.

impl Bench {
    /// Another firmware's node with `u` on the bus, rebooting into `k`.
    fn klipper(&mut self, u: Uuid, k: Option<SharedNode>) -> SharedOther {
        let o: SharedOther = Arc::new(Mutex::new(CanOther::new(u, k)));
        self._ends.push(attach_other(&self.bus, o.clone()));
        o
    }
}

/// The board runs Klipper: its Katapult node (`katapult`) appears only when
/// the other firmware's node gets its reboot request; without one it
/// restarts as itself.
fn bench_klipper(back: Option<u64>, katapult: bool) -> (Bench, SharedOther) {
    let mut b = bench(&UID, false, back);
    b.node.lock().unwrap().present = false;
    let k = katapult.then(|| b.node.clone());
    let o = b.klipper(uuid(), k);
    (b, o)
}

/// A Kiseki device of another board on the same bus.
fn bystander(b: &Bench) -> SimHandle {
    let mut cfg = sim_cfg_suffix(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12], OLD, false);
    cfg.device_id = DeviceId::new("bed").unwrap();
    spawn_can_virtual(b.bus.endpoint(), &b.clock, cfg)
}

fn by_uuid_all(u: Uuid) -> Request {
    Request {
        katapult_uuid: Some(u),
        yes: true,
        accept_unknown_state: true,
        ..Request::default()
    }
}

fn reboot_frame(u: &Uuid) -> Vec<u8> {
    let mut v = vec![0x02];
    v.extend_from_slice(u);
    v
}

/// The named board answers the query as Klipper: one `[0x02, uuid]`, it
/// reboots into Katapult under the same UUID, is written and comes back.
/// Another Klipper node, a waiting Katapult node and a Kiseki device on
/// the bus are left alone.
#[test]
fn klipper_board_is_rebooted_and_written() {
    let (mut b, o) = bench_klipper(Some(NEW), true);
    let stray = b.klipper([7, 7, 7, 7, 7, 7], None);
    let waiting = b.other([1, 1, 1, 1, 1, 1], None);
    let bed = bystander(&b);
    let mut e = CanEnv::new(b);
    let r = run_req(&mut e, "vcan-test95", by_uuid_all(uuid()));
    assert!(
        r.as_ref().is_ok_and(|m| m.contains("ready as 'tool'")),
        "{r:?}\n{:#?}",
        e.log
    );
    assert!(written(&e));
    let o = o.lock().unwrap();
    assert_eq!(o.rebooted, 1);
    assert_eq!(o.reboot_requests, vec![reboot_frame(&uuid())]);
    let s = stray.lock().unwrap();
    assert_eq!(s.rebooted, 0, "another Klipper node is not rebooted");
    assert!(s.present);
    assert!(waiting.lock().unwrap().dev.commands.is_empty());
    assert!(!bed.is_finished(), "the Kiseki device was not reset");
    assert!(e.said(&format!(
        "Asked {} to reboot into Katapult",
        uuid_hex(&uuid())
    )));
    assert!(e.said("as another firmware (Klipper)"), "{:#?}", e.log);
}

/// The unknown state and the unchecked identity: no terminal needs
/// --yes and --accept-unknown-state; a terminal is asked once; "no"
/// sends nothing.
#[test]
fn klipper_board_confirmation() {
    let (b, o) = bench_klipper(Some(NEW), true);
    let mut e = CanEnv::new(b);
    for r in [
        Request {
            katapult_uuid: Some(uuid()),
            yes: true,
            ..Request::default()
        },
        Request {
            katapult_uuid: Some(uuid()),
            accept_unknown_state: true,
            ..Request::default()
        },
    ] {
        let f = run_req(&mut e, "vcan-test96", r).unwrap_err();
        assert_eq!(f.kind, ExitKind::Refused);
        assert!(
            f.message
                .to_string()
                .contains("--yes --accept-unknown-state"),
            "{}",
            f.message
        );
    }
    assert_eq!(e.asked, 0);
    e.interactive = true;
    e.answer = false;
    let named = Request {
        katapult_uuid: Some(uuid()),
        no_backup: true,
        ..Request::default()
    };
    let f = run_req(&mut e, "vcan-test96", named.clone()).unwrap_err();
    assert_eq!(f.kind, ExitKind::Refused);
    assert_eq!(e.asked, 1, "one question for both");
    assert!(
        e.said("the state of 'tool' is unknown: it runs another firmware (Klipper)"),
        "{:#?}",
        e.log
    );
    // The whole text before the question (user, K-1399).
    let hex = uuid_hex(&uuid());
    let at = e
        .log
        .iter()
        .rposition(|l| l.contains("as another firmware (Klipper)"))
        .unwrap();
    let said: Vec<&str> = e.log[at..].iter().map(String::as_str).collect();
    assert_eq!(
        said,
        [
            format!("UUID {hex} answers on vcan-test96 as another firmware (Klipper)").as_str(),
            format!("UUID {hex} will be asked to reboot into Katapult").as_str(),
            "No backup of its firmware is taken before the write (--no-backup)",
            "the state of 'tool' is unknown: it runs another firmware (Klipper)",
            "? Continue?",
        ]
    );
    assert!(o.lock().unwrap().reboot_requests.is_empty());
    assert!(e.b.node.lock().unwrap().dev.commands.is_empty());
    // A terminal and "yes", no flags: one question, then written.
    e.answer = true;
    let r = run_req(&mut e, "vcan-test96", named);
    assert!(r.is_ok(), "{r:?}\n{:#?}", e.log);
    assert_eq!(e.asked, 2);
    assert!(written(&e));
}

/// Both flags answer both questions, on a terminal too (the shared rules).
#[test]
fn klipper_board_flags_on_a_terminal() {
    let (b, _o) = bench_klipper(Some(NEW), true);
    let mut e = CanEnv::new(b);
    e.interactive = true;
    let r = run_req(&mut e, "vcan-test102", by_uuid_all(uuid()));
    assert!(r.is_ok(), "{r:?}\n{:#?}", e.log);
    assert_eq!(e.asked, 0);
}

/// A UUID that is not the Klipper node's: it is never asked to reboot
/// (the run fails as for any UUID nobody answers to), and the refusal
/// lists the Klipper node as such.
#[test]
fn klipper_wrong_uuid_is_not_rebooted() {
    let (b, o) = bench_klipper(Some(NEW), true);
    let mut e = CanEnv::new(b);
    let f = run_req(&mut e, "vcan-test97", by_uuid_all([5, 5, 5, 5, 5, 5])).unwrap_err();
    assert_eq!(f.kind, ExitKind::Refused, "{}", f.message);
    let m = f.message.to_string();
    assert!(m.contains("Katapult UUID 050505050505: no answer"), "{m}");
    assert!(
        m.contains(&format!("{} (another firmware", uuid_hex(&uuid()))),
        "{m}"
    );
    let o = o.lock().unwrap();
    assert!(o.reboot_requests.is_empty(), "no reboot request at all");
    assert!(o.present);
    assert!(e.b.node.lock().unwrap().dev.commands.is_empty());
}

/// Named by the config only (no --katapult-uuid): no Kiseki device, so
/// refused; the Klipper node is listed and --katapult-uuid named; never
/// matched by anything else.
#[test]
fn klipper_board_without_uuid_is_refused() {
    let (b, o) = bench_klipper(Some(NEW), true);
    let mut e = CanEnv::new(b);
    let f = run_req(&mut e, "vcan-test98", Request::default()).unwrap_err();
    assert_eq!(f.kind, ExitKind::Refused);
    let m = f.message.to_string();
    assert!(
        m.contains("--katapult-uuid") && m.contains("Klipper"),
        "{m}"
    );
    assert!(
        m.contains(&format!("{} (another firmware", uuid_hex(&uuid()))),
        "{m}"
    );
    assert!(o.lock().unwrap().reboot_requests.is_empty());
}

/// A Klipper node its own host holds (a node id: silent to the query) is
/// never asked to reboot, even with the right UUID and every flag; the
/// refusal says to stop that host.
#[test]
fn klipper_board_held_by_its_host_is_refused() {
    let (b, o) = bench_klipper(Some(NEW), true);
    o.lock().unwrap().node = Some(5);
    let mut e = CanEnv::new(b);
    let f = run_req(&mut e, "vcan-test99", by_uuid_all(uuid())).unwrap_err();
    assert_eq!(f.kind, ExitKind::Refused, "{}", f.message);
    assert!(
        f.message.to_string().contains("Stop that host"),
        "{}",
        f.message
    );
    let o = o.lock().unwrap();
    assert!(o.reboot_requests.is_empty());
    assert!(o.present);
    // What reaches a host-held node, exactly: the query, the set-id for
    // node 128 and GET_CANBUS_ID on 0x200 (the Katapult path for a node
    // still holding an id), and the query of the refusal's node list.
    // Never `[0x02, ...]`. Its host's ids (node 5) are not used.
    let mut set_id = vec![0x11];
    set_id.extend_from_slice(&uuid());
    set_id.push(128);
    let admin: Vec<_> = o.frames.iter().filter(|(id, _)| *id == 0x3F0).collect();
    assert_eq!(
        admin,
        [&(0x3F0, vec![0x00]), &(0x3F0, set_id), &(0x3F0, vec![0x00])],
        "{:x?}",
        o.frames
    );
    let others: Vec<_> = o
        .frames
        .iter()
        .filter(|(id, _)| *id != 0x3F0 && *id != 0x200)
        .collect();
    assert!(others.is_empty(), "{others:x?}");
    assert!(
        o.frames.iter().any(|(id, _)| *id == 0x200),
        "{:x?}",
        o.frames
    );
}

/// A Klipper node with id 128 whose host is busy: the frames on 0x201
/// during the first query refuse the run before the set-id; only the
/// query reached the bus, for every `--katapult-uuid` path (here the named
/// UUID is a waiting Katapult node).
#[test]
fn traffic_on_node_128_refuses_before_the_set_id() {
    let (mut b, o) = bench_klipper(Some(NEW), true);
    {
        let mut o = o.lock().unwrap();
        o.node = Some(128);
        o.host_talks = true;
    }
    let waiting = b.other([1, 1, 1, 1, 1, 1], None);
    let mut e = CanEnv::new(b);
    for u in [uuid(), [1, 1, 1, 1, 1, 1]] {
        let f = run_req(&mut e, "vcan-test103", by_uuid_all(u)).unwrap_err();
        assert_eq!(f.kind, ExitKind::Refused, "{}", f.message);
        let m = f.message.to_string();
        assert!(
            m.contains("frames on 0x201") && m.contains("Klipper host"),
            "{m}"
        );
    }
    let o = o.lock().unwrap();
    let sent: Vec<_> = o
        .frames
        .iter()
        .filter(|(id, _)| *id != 0x201 && *id != 0x3F1)
        .collect();
    assert_eq!(
        sent,
        [&(0x3F0, vec![0x00]), &(0x3F0, vec![0x00])],
        "{:x?}",
        o.frames
    );
    assert!(o.reboot_requests.is_empty());
    assert!(waiting.lock().unwrap().dev.commands.is_empty());
    assert_eq!(waiting.lock().unwrap().node, None);
    assert_eq!(e.asked, 0);
}

/// On a terminal one flag alone still leaves one question: only --yes
/// (the state unknown is asked), only --accept-unknown-state (the
/// identity is asked).
#[test]
fn klipper_board_one_flag_on_a_terminal_asks_once() {
    for (yes, accept) in [(true, false), (false, true)] {
        let (b, o) = bench_klipper(Some(NEW), true);
        let mut e = CanEnv::new(b);
        e.interactive = true;
        e.answer = false;
        let r = Request {
            katapult_uuid: Some(uuid()),
            yes,
            accept_unknown_state: accept,
            ..Request::default()
        };
        let f = run_req(&mut e, "vcan-test104", r).unwrap_err();
        assert_eq!(f.kind, ExitKind::Refused, "{}", f.message);
        assert_eq!(e.asked, 1, "yes={yes} accept={accept}: {:#?}", e.log);
        let state = "the state of 'tool' is unknown: it runs another firmware (Klipper)";
        let n = e.log.iter().filter(|l| l.contains(state)).count();
        assert_eq!(n, 1, "said once: {:#?}", e.log);
        assert_eq!(e.said("--accept-unknown-state: continuing"), accept);
        assert!(o.lock().unwrap().reboot_requests.is_empty());
    }
}

/// The re-query finds the UUID already waiting in Katapult (the board
/// was rebooted meanwhile): written without any `[0x02, ...]`.
#[test]
fn klipper_board_found_in_katapult_at_the_requery() {
    let (b, o) = bench_klipper(Some(NEW), true);
    let mut e = CanEnv::new(b);
    e.interactive = true;
    e.on_confirm_other = Some(o.clone());
    e.on_confirm = Some(e.b.node.clone());
    let r = run_req(
        &mut e,
        "vcan-test105",
        Request {
            katapult_uuid: Some(uuid()),
            ..Request::default()
        },
    );
    assert!(r.is_ok(), "{r:?}\n{:#?}", e.log);
    assert_eq!(e.asked, 1);
    assert!(written(&e));
    assert!(o.lock().unwrap().reboot_requests.is_empty());
    assert!(
        e.said(&format!("Katapult UUID {} answers", uuid_hex(&uuid()))),
        "{:#?}",
        e.log
    );
}

/// Its host takes it while the question waits: the query right before the
/// request no longer shows it, nothing is sent to it.
#[test]
fn klipper_board_taken_meanwhile_is_not_rebooted() {
    let (b, o) = bench_klipper(Some(NEW), true);
    let mut e = CanEnv::new(b);
    e.interactive = true;
    e.on_confirm_other = Some(o.clone());
    let f = run_req(
        &mut e,
        "vcan-test100",
        Request {
            katapult_uuid: Some(uuid()),
            ..Request::default()
        },
    )
    .unwrap_err();
    assert_eq!(f.kind, ExitKind::Refused, "{}", f.message);
    assert!(
        f.message.to_string().contains("no longer answers"),
        "{}",
        f.message
    );
    assert_eq!(e.asked, 1);
    assert!(o.lock().unwrap().reboot_requests.is_empty());
}

/// A Klipper board without Katapult: no Katapult node answers, nothing
/// written, and the failure says to switch the board off, since it may sit
/// in its ROM loader (decision 9).
#[test]
fn klipper_board_without_katapult_fails_unwritten() {
    let (b, o) = bench_klipper(Some(NEW), false);
    let mut e = CanEnv::new(b);
    let f = run_req(&mut e, "vcan-test101", by_uuid_all(uuid())).unwrap_err();
    assert_eq!(f.kind, ExitKind::Failed, "{}", f.message);
    let m = f.message.to_string();
    assert!(
        m.contains("nothing was written")
            && m.contains("Without Katapult")
            && m.contains("Switch the board off and on")
            && m.contains("ROM loader"),
        "{m}"
    );
    assert_eq!(o.lock().unwrap().rebooted, 1);
    assert!(e.b.node.lock().unwrap().dev.commands.is_empty());
}

/// After the reboot request, an interrupt or a failing query while
/// Katapult has not answered: the failure says to switch the board off and on (it
/// may be in its ROM loader), never that its old image is intact.
#[test]
fn klipper_board_not_found_after_the_reboot_says_power_cycle_it() {
    for query_fails in [false, true] {
        let (b, o) = bench_klipper(Some(NEW), false);
        let mut e = CanEnv::new(b);
        if query_fails {
            e.fail_after_reboot = Some(o.clone());
        } else {
            e.interrupt_after_reboot = Some(o.clone());
        }
        let f = run_req(&mut e, "vcan-test106", by_uuid_all(uuid())).unwrap_err();
        assert_eq!(f.kind, ExitKind::Failed, "{}", f.message);
        let m = f.message.to_string();
        let want = if query_fails {
            "the Katapult query on"
        } else {
            "interrupted while waiting"
        };
        assert!(
            m.contains(want)
                && m.contains("nothing was written")
                && m.contains("Switch the board off and on")
                && m.contains("ROM loader")
                && !m.contains("intact"),
            "{m}"
        );
        assert_eq!(o.lock().unwrap().rebooted, 1);
        assert!(e.b.node.lock().unwrap().dev.commands.is_empty());
    }
}

// ---------------------------------------------------------------- backup

fn run_backup(e: &mut CanEnv, r: Request) -> Result<String, Failure> {
    kiseki_link::owner::private_lock_dir_for_tests();
    let mut p = plan(target("vcan-test90"), r)?;
    p.timeouts.come_back = Duration::from_secs(3);
    p.timeouts.bootloader = Duration::from_secs(3);
    crate::backup(&p, e)
}

const EBB_WINDOW: u32 = 0x0802_0000;

fn assert_read_only_the_window(e: &CanEnv) {
    let n = e.b.node.lock().unwrap();
    assert!(!n.dev.commands.contains(&0x12), "a SEND_BLOCK was sent");
    assert!(!n.dev.commands.contains(&0x13), "an EOF was sent");
    assert_eq!(n.dev.read_addrs.len(), (EBB_WINDOW - START) as usize / 64);
    assert!(
        n.dev
            .read_addrs
            .iter()
            .all(|&a| (START..EBB_WINDOW).contains(&a))
    );
    assert!(n.dev.completed);
}

/// A board running Kiseki on CAN: asked into Katapult by its computed
/// UUID, the window read, and it comes back as the image it ran.
#[test]
fn backup_of_a_kiseki_can_board() {
    let dir = crate::backup::test_dir("can-kiseki");
    let mut e = CanEnv::new(bench(&UID, true, Some(OLD)));
    let ok = run_backup(&mut e, crate::backup::test_request(&dir, "tool")).unwrap();
    assert!(ok.contains("ready as 'tool'"), "{ok}");
    assert_read_only_the_window(&e);
    let bin = std::fs::read(dir.join("tool.bin")).unwrap();
    assert_eq!(bin, vec![0x11; 4096]);
    let r = crate::backup::test_record(&dir.join("tool.backup.kdl"));
    assert_eq!(r.sha256, crate::backup::sha256_hex(&bin));
    assert_eq!(
        r.link,
        crate::backup::LinkRec::Can {
            interface: "vcan-test90".into(),
            katapult_uuid: crate::katapult::can::uuid_hex(&uuid()),
        }
    );
    assert_eq!(r.uid_hash, Some(uid_hash(&UID)));
    assert!(
        matches!(&r.ran, crate::backup::Ran::Kiseki { device_id, build_hash, .. }
            if device_id == "tool" && *build_hash == OLD),
        "{:?}",
        r.ran
    );
}

/// A board running Klipper, named by --katapult-uuid (K-925's entry): the
/// reboot request, the read, and it answers as Klipper again.
#[test]
fn backup_of_a_klipper_can_node() {
    let dir = crate::backup::test_dir("can-klipper");
    let (b, o) = bench_klipper(None, true);
    o.lock().unwrap().returns = true;
    let mut e = CanEnv::new(b);
    let r = Request {
        backup: crate::backup::test_request(&dir, "tool").backup,
        ..by_uuid_all(uuid())
    };
    let ok = run_backup(&mut e, r).unwrap();
    assert!(ok.contains("as another firmware's node again"), "{ok}");
    assert_eq!(o.lock().unwrap().rebooted, 1);
    assert_read_only_the_window(&e);
    let r = crate::backup::test_record(&dir.join("tool.backup.kdl"));
    assert!(
        matches!(r.ran, crate::backup::Ran::Klipper { .. }),
        "{:?}",
        r.ran
    );
    // one that does not come back as Klipper: a failure, the files kept
    let dir = crate::backup::test_dir("can-klipper-gone");
    let (b, _o) = bench_klipper(None, true);
    let mut e = CanEnv::new(b);
    let r = Request {
        backup: crate::backup::test_request(&dir, "tool").backup,
        ..by_uuid_all(uuid())
    };
    let f = run_backup(&mut e, r).unwrap_err();
    assert_eq!(f.kind, ExitKind::Failed);
    assert!(
        f.message
            .to_string()
            .contains("the backup itself is complete"),
        "{}",
        f.message
    );
    assert!(dir.join("tool.bin").exists());
}

/// A board already waiting in Katapult on CAN: read directly, recorded as
/// `unknown`; what it runs afterwards is a notice only.
#[test]
fn backup_of_a_waiting_can_node() {
    let dir = crate::backup::test_dir("can-waiting");
    let mut e = CanEnv::new(bench(&UID, false, None));
    let r = Request {
        katapult_uuid: Some(uuid()),
        yes: true,
        backup: crate::backup::test_request(&dir, "tool").backup,
        ..Request::default()
    };
    let ok = run_backup(&mut e, r).unwrap();
    assert!(ok.contains("not checked"), "{ok}");
    assert!(e.said("is not checked"));
    assert_read_only_the_window(&e);
    let r = crate::backup::test_record(&dir.join("tool.backup.kdl"));
    assert!(
        matches!(r.ran, crate::backup::Ran::Unknown { .. }),
        "{:?}",
        r.ran
    );
}

/// S3: a CAN node running Klipper, flashed with the automatic backup: the
/// window is read into the pair after the reboot and CONNECT, before the
/// first SEND_BLOCK, and recorded as Klipper; then the node is written.
#[test]
fn flash_backs_up_a_klipper_can_node_first() {
    let dir = crate::backup::test_dir("can-auto-klipper");
    let (b, _o) = bench_klipper(Some(NEW), true);
    let mut e = CanEnv::new(b);
    let r = Request {
        auto_backup: crate::tests_katapult::auto_req(&dir).auto_backup,
        ..by_uuid_all(uuid())
    };
    let r = run_req(&mut e, "vcan-test-auto1", r);
    assert!(
        r.as_ref().is_ok_and(|m| m.contains("ready as 'tool'")),
        "{r:?}"
    );
    assert!(written(&e));
    let n = e.b.node.lock().unwrap();
    let first_send = n.dev.commands.iter().position(|&k| k == 0x12).unwrap();
    let reads = n.dev.commands[..first_send]
        .iter()
        .filter(|&&k| k == 0x14)
        .count();
    assert_eq!(reads, 1 + (EBB_WINDOW - START) as usize / 64 + 2);
    drop(n);
    let rec = crate::backup::test_record(&dir.join("tool-20261219T102231Z.backup.kdl"));
    assert!(
        matches!(rec.ran, crate::backup::Ran::Klipper { .. }),
        "{:?}",
        rec.ran
    );
    assert!(matches!(rec.link, crate::backup::LinkRec::Can { .. }));
}

// ---------------------------------------------------------------- restore

fn run_restore(e: &mut CanEnv, file: &std::path::Path, r: Request) -> Result<String, Failure> {
    kiseki_link::owner::private_lock_dir_for_tests();
    let spec = crate::restore::load(file)?;
    let mut p = plan(
        target("vcan-test90"),
        Request {
            restore: Some(spec),
            ..r
        },
    )?;
    p.timeouts.come_back = Duration::from_secs(3);
    p.timeouts.bootloader = Duration::from_secs(3);
    crate::restore(&p, e)
}

/// S2 on CAN: a Klipper node backed up, then restored from that pair (the
/// reboot request again, every block written and read back, the node
/// answering as another firmware); a record of another UUID is refused
/// before anything is sent.
#[test]
fn restore_of_a_klipper_can_node() {
    let dir = crate::backup::test_dir("can-restore");
    let (b, o) = bench_klipper(None, true);
    o.lock().unwrap().returns = true;
    let mut e = CanEnv::new(b);
    let r = Request {
        backup: crate::backup::test_request(&dir, "tool").backup,
        ..by_uuid_all(uuid())
    };
    run_backup(&mut e, r).unwrap();
    let kept = std::fs::read(dir.join("tool.bin")).unwrap();
    e.b.node.lock().unwrap().dev.flash[..64].fill(0x99);
    let file = dir.join("tool.bin");
    let ok = run_restore(&mut e, &file, by_uuid_all(uuid())).unwrap();
    assert!(ok.contains("Restored"), "{ok}");
    assert!(ok.contains("as another firmware's node again"), "{ok}");
    assert_eq!(o.lock().unwrap().rebooted, 2);
    let n = e.b.node.lock().unwrap();
    assert!(n.dev.completed);
    assert_eq!(&n.dev.flash[..kept.len()], kept.as_slice());
    drop(n);
    // the record names another node: refused, nothing sent
    let rec = dir.join("tool.backup.kdl");
    let text = std::fs::read_to_string(&rec).unwrap();
    let hex = crate::katapult::can::uuid_hex(&uuid());
    std::fs::write(&rec, text.replace(&hex, "0a1b2c3d4e5f")).unwrap();
    let commands = e.b.node.lock().unwrap().dev.commands.len();
    let f = run_restore(&mut e, &file, by_uuid_all(uuid())).unwrap_err();
    assert_eq!(f.kind, ExitKind::Refused);
    assert!(
        f.message.to_string().contains("Katapult CAN UUID"),
        "{}",
        f.message
    );
    assert_eq!(o.lock().unwrap().rebooted, 2);
    assert_eq!(e.b.node.lock().unwrap().dev.commands.len(), commands);
}
