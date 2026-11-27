// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! CAN discovery end to end in virtual time: the host's passive scan and
//! bring-up against simulated devices (`kiseki_sim::spawn_can_virtual`,
//! device side in `kiseki_fw_core::can_node`) on an in-memory multi-node
//! CAN bus with seeded latency, jitter and loss.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_host::Client;
use kiseki_host::HostError;
use kiseki_host::can_discovery::{BusScan, DiscoveryOptions, bring_up, passive_scan, reset};
use kiseki_link::can::CanFrameIo;
use kiseki_link::can_discovery::{Msg, Scope, node_ids};
use kiseki_link::canlink::CanLink;
use kiseki_link::membus::{MemBusEnd, MemCanBus};
use kiseki_proto::{DeviceId, SCHEMA_HASH};
use kiseki_sim::{SimConfig, SimHandle, spawn_can_virtual};
use kiseki_time::{Clock, World};
use std::time::Duration;

type Links = Vec<(u8, CanLink<MemBusEnd>)>;

fn world() -> (Clock, MemCanBus) {
    let clock = World::new(7);
    let bus = MemCanBus::new(&clock, 7);
    bus.set_latency(Duration::from_micros(150), Duration::from_micros(100));
    (clock, bus)
}

fn sim(id: &str, uid: &[u8], key: Option<u64>) -> SimConfig {
    SimConfig {
        device_id: DeviceId::new(id).unwrap(),
        unique_id: uid.to_vec(),
        discovery_key: key,
        link: kiseki_proto::LinkKind::Can,
        ..SimConfig::default()
    }
}

fn dev(clock: &Clock, bus: &MemCanBus, id: &str, uid: &[u8], key: Option<u64>) -> SimHandle {
    spawn_can_virtual(bus.endpoint(), clock, sim(id, uid, key))
}

fn node_link(clock: &Clock, bus: &MemCanBus, n: u8) -> CanLink<MemBusEnd> {
    let (tx, rx) = node_ids(n);
    CanLink::with_clock(bus.endpoint(), tx, rx, clock.clone())
}

fn up(clock: &Clock, bus: &MemCanBus) -> (BusScan, Links) {
    let r = bring_up(
        &mut bus.endpoint(),
        clock,
        &DiscoveryOptions::default(),
        false,
        |n| Ok(node_link(clock, bus, n)),
    )
    .unwrap();
    println!(
        "bring-up: {} devices, {} commands, warnings {:?}",
        r.0.devices.len(),
        r.0.queries,
        r.0.warnings
    );
    r
}

fn passive(clock: &Clock, bus: &MemCanBus) -> BusScan {
    let s = passive_scan(&mut bus.endpoint(), clock, &DiscoveryOptions::default()).unwrap();
    println!(
        "passive: {} devices, {} commands, warnings {:?}",
        s.devices.len(),
        s.queries,
        s.warnings
    );
    s
}

fn take(links: &mut Links, node: u8) -> CanLink<MemBusEnd> {
    let p = links.iter().position(|(n, _)| *n == node).unwrap();
    links.swap_remove(p).1
}

fn ids(s: &BusScan) -> Vec<String> {
    let mut v: Vec<String> = s
        .devices
        .iter()
        .map(|d| d.id().unwrap().to_string())
        .collect();
    v.sort();
    v
}

/// Deterministic generator (SplitMix64) for seeded key sets and loss.
fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[test]
fn empty_bus_and_one_device() {
    let (clock, bus) = world();
    let (s, _) = up(&clock, &bus);
    assert!(s.devices.is_empty());
    assert_eq!(s.id_list(), "none");

    let d = dev(&clock, &bus, "toolhead", b"uid-1", None);
    let t0 = clock.now();
    let (s, mut links) = up(&clock, &bus);
    let took = clock.elapsed(t0);
    assert_eq!(ids(&s), ["toolhead"]);
    let b = &s.devices[0];
    assert_eq!(b.node, Some(0));
    assert_eq!(b.identity.as_ref().unwrap().schema_hash, SCHEMA_HASH);
    assert!(s.warnings.is_empty(), "{:?}", s.warnings);
    assert!(s.collisions.is_empty());
    // Guard 150 ms, then well under a second of virtual time.
    assert!(took < Duration::from_millis(600), "{took:?}");
    let mut c = Client::new(take(&mut links, 0));
    let info = c.identify().unwrap();
    assert_eq!(info.link, kiseki_proto::LinkKind::Can);
    assert_eq!(c.identity().unwrap().device_id.as_str(), "toolhead");
    drop(c);
    d.stop().unwrap();
}

/// The passive scan shows the ids, keys and node ids of assigned and
/// unassigned devices without changing any assignment.
#[test]
fn passive_scan_changes_nothing_and_shows_unassigned_ids() {
    let (clock, bus) = world();
    let a = dev(&clock, &bus, "main", b"a", None);
    // Fresh bus: both unassigned.
    let b = dev(&clock, &bus, "tool", b"b", None);
    let s = passive(&clock, &bus);
    assert_eq!(ids(&s), ["main", "tool"]);
    assert!(s.devices.iter().all(|d| d.node.is_none()));
    // A host brings the bus up and uses node 0 / 1; then a third device
    // appears (hot-plug, unassigned).
    let (up_scan, mut links) = up(&clock, &bus);
    let late = dev(&clock, &bus, "late", b"c", None);
    let mut c0 = Client::new(take(&mut links, 0));
    c0.identify().unwrap();
    let frames_before = bus.frames();
    let s = passive(&clock, &bus);
    assert_eq!(ids(&s), ["late", "main", "tool"]);
    let node_of = |s: &BusScan, id: &str| s.with_id(id)[0].node;
    for d in &up_scan.devices {
        assert_eq!(node_of(&s, d.id().unwrap()), d.node);
    }
    assert_eq!(node_of(&s, "late"), None);
    assert!(bus.frames() > frames_before);
    // The running session is undisturbed: the device still answers on its
    // node, and nothing was reset.
    for _ in 0..5 {
        c0.request::<kiseki_proto::GetClock>(&()).unwrap();
    }
    let again = passive(&clock, &bus);
    assert_eq!(node_of(&again, "late"), None);
    drop(c0);
    for d in [a, b, late] {
        d.stop().unwrap();
    }
}

/// 30 devices: keys sharing an 11-nibble prefix, keys sharing 6 nibbles,
/// the extremes, and seeded random keys; 30 % loss (seeded) of every
/// single-frame discovery answer, plus jitter. Every one is found (retries,
/// repeats and further rounds), each node once, in both the passive scan
/// and bring-up. The multi-frame identity is lost whole once per device.
#[test]
fn thirty_devices_adversarial_keys_with_loss() {
    let (clock, bus) = world();
    let mut keys: Vec<u64> = Vec::new();
    for n in 0..10u64 {
        keys.push(0xabcd_ef01_2340 | n);
    }
    for n in 0..6u64 {
        keys.push(0x1234_5600_0000 | (n << 20));
    }
    keys.extend([0, 0xffff_ffff_ffff, 0x8000_0000_0000, 0x7fff_ffff_ffff]);
    let mut seed = 0x5eed_u64;
    while keys.len() < 30 {
        keys.push(splitmix(&mut seed) >> 16);
    }
    let devs: Vec<SimHandle> = keys
        .iter()
        .enumerate()
        .map(|(i, &k)| dev(&clock, &bus, &format!("dev-{i:02}"), &[i as u8], Some(k)))
        .collect();
    let mut rng = 0x1055_u64;
    // Endpoints 0..30 are the devices.
    let mut first_identity = std::collections::BTreeSet::new();
    bus.set_fault(Some(Box::new(move |f, from, _| {
        if from >= 30 {
            return true;
        }
        if f.id == kiseki_link::can_discovery::IDENTITY_ID {
            // The first identity reply of each device is lost (its first
            // frame), the retry gets through.
            let start = f.data[0] & 0x80 != 0;
            return !(start && first_identity.insert(from));
        }
        !kiseki_link::can_discovery::is_discovery_id(f.id) || splitmix(&mut rng) % 100 >= 30
    })));
    let lossy = DiscoveryOptions {
        tries: 4,
        rounds: 8,
        ..DiscoveryOptions::default()
    };
    let mut want = keys.clone();
    want.sort();
    let s = passive_scan(&mut bus.endpoint(), &clock, &lossy).unwrap();
    println!(
        "passive with loss: {} commands, {} warnings",
        s.queries,
        s.warnings.len()
    );
    let found: Vec<u64> = s.devices.iter().map(|d| d.key).collect();
    assert_eq!(found, want, "{:?}", s.warnings);
    assert!(
        s.devices.iter().all(|d| d.identity.is_ok()),
        "{:?}",
        s.devices
    );
    let (s, links) = bring_up(&mut bus.endpoint(), &clock, &lossy, false, |n| {
        Ok(node_link(&clock, &bus, n))
    })
    .unwrap();
    let mut found: Vec<u64> = s.devices.iter().map(|d| d.key).collect();
    found.sort();
    assert_eq!(found, want, "{:?}", s.warnings);
    let mut nodes: Vec<u8> = s.devices.iter().filter_map(|d| d.node).collect();
    nodes.sort();
    assert_eq!(nodes, (0..30).collect::<Vec<u8>>());
    assert!(s.collisions.is_empty());
    drop(links);
    bus.set_fault(None);
    for d in devs {
        d.stop().unwrap();
    }
}

/// A device whose every answer is lost is reported, not silently dropped.
#[test]
fn total_loss_of_one_device_is_reported() {
    let (clock, bus) = world();
    let a = dev(&clock, &bus, "a", b"1", Some(0x1000_0000_0000));
    let b = dev(&clock, &bus, "b", b"2", Some(0x2000_0000_0000));
    // Device b (endpoint 1): only its answer to the root query arrives.
    bus.set_fault(Some(Box::new(move |f, from, _| {
        from != 1 || f.bytes().get(..2) == Some(&[0x82, 0x80][..])
    })));
    let s = passive(&clock, &bus);
    assert_eq!(ids(&s), ["a"]);
    assert!(
        s.warnings
            .iter()
            .any(|w| w.contains("no answer for prefix")),
        "{:?}",
        s.warnings
    );
    a.stop().unwrap();
    b.stop().unwrap();
}

#[test]
fn host_restart_resets_stale_assignments() {
    let (clock, bus) = world();
    let a = dev(&clock, &bus, "a", b"1", None);
    let b = dev(&clock, &bus, "b", b"2", None);
    let (s1, l1) = up(&clock, &bus);
    assert_eq!(ids(&s1), ["a", "b"]);
    drop(l1);
    // Without a reset nothing answers an unassigned-scope root query.
    let mut h = bus.endpoint();
    h.try_send_frame(
        &Msg::Query {
            scope: Scope::Unassigned,
            k: 0,
            prefix: 0,
        }
        .to_frame(),
    )
    .unwrap();
    let mut replies = 0;
    while let Some(f) =
        kiseki_link::mem::BlockingCanIo::recv_frame_timeout(&mut h, Duration::from_millis(50))
            .unwrap()
    {
        replies += usize::from(matches!(Msg::from_frame(&f), Some(Msg::Reply { .. })));
    }
    assert_eq!(replies, 0);
    // A new host: the reset makes them assignable again.
    let (s2, _l2) = up(&clock, &bus);
    assert_eq!(ids(&s2), ["a", "b"]);
    a.stop().unwrap();
    b.stop().unwrap();
}

#[test]
fn device_reset_mid_session_goes_silent_and_is_found_again() {
    let (clock, bus) = world();
    let a = dev(&clock, &bus, "a", b"a", None);
    let b = dev(&clock, &bus, "b", b"b", None);
    let (s, mut links) = up(&clock, &bus);
    let node_b = s.with_id("b")[0].node.unwrap();
    let mut cb = Client::new(take(&mut links, node_b));
    cb.timeout = Duration::from_millis(300);
    cb.identify().unwrap();
    b.stop().unwrap();
    let b2 = dev(&clock, &bus, "b", b"b", None);
    // It does not talk on its old node id.
    assert!(matches!(cb.identify_stable(), Err(HostError::Timeout(_))));
    // The passive scan shows it unassigned, `a` still on its node.
    let p = passive(&clock, &bus);
    assert_eq!(p.with_id("b")[0].node, None);
    assert!(p.with_id("a")[0].node.is_some());
    drop(cb);
    drop(links);
    let (s, mut links) = up(&clock, &bus);
    let node_b = s.with_id("b")[0].node.unwrap();
    let mut cb = Client::new(take(&mut links, node_b));
    assert_eq!(cb.identify_stable().unwrap().device_id.as_str(), "b");
    a.stop().unwrap();
    b2.stop().unwrap();
}

#[test]
fn duplicate_ids_are_reported() {
    let (clock, bus) = world();
    let a = dev(&clock, &bus, "dup", b"chip-1", None);
    let b = dev(&clock, &bus, "dup", b"chip-2", None);
    let c = dev(&clock, &bus, "other", b"chip-3", None);
    for s in [passive(&clock, &bus), up(&clock, &bus).0] {
        assert_eq!(s.devices.len(), 3);
        assert_eq!(s.duplicate_ids(), ["dup"]);
        assert!(
            s.warnings
                .iter()
                .any(|w| w.contains("device id `dup` is used by 2 devices")),
            "{:?}",
            s.warnings
        );
    }
    for d in [a, b, c] {
        d.stop().unwrap();
    }
}

/// Two boards with the same UID and id (clones): one key, two devices.
/// The twin check finds them; the key is never assigned.
#[test]
fn identical_keys_are_a_collision_never_assigned() {
    let (clock, bus) = world();
    let mut c1 = sim("clone", b"same-uid", None);
    c1.nonce = Some(0x1111_1111);
    let mut c2 = c1.clone();
    c2.nonce = Some(0x1111_2111); // differs in one nibble only
    let a = spawn_can_virtual(bus.endpoint(), &clock, c1);
    let b = spawn_can_virtual(bus.endpoint(), &clock, c2);
    let ok = dev(&clock, &bus, "fine", b"x", None);
    let p = passive(&clock, &bus);
    assert_eq!(p.collisions.len(), 1);
    assert_eq!(ids(&p), ["fine"]);
    let (s, links) = up(&clock, &bus);
    assert_eq!(s.collisions.len(), 1);
    assert_eq!(ids(&s), ["fine"]);
    assert_eq!(links.len(), 1);
    // The clones hold no node id.
    let p = passive(&clock, &bus);
    assert_eq!(p.collisions.len(), 1);
    for d in [a, b, ok] {
        d.stop().unwrap();
    }
}

/// Bring-up refuses to reset a bus another host is using, unless forced;
/// the passive scan works regardless and a foreign command is reported.
#[test]
fn reset_guard_refuses_a_busy_bus() {
    let (clock, bus) = world();
    let a = dev(&clock, &bus, "a", b"1", None);
    let (_s, mut links) = up(&clock, &bus);
    // The first host keeps talking to its device.
    let mut c = Client::new(take(&mut links, 0));
    let chatter = {
        let clock2 = clock.clone();
        clock
            .spawn("other-host", move || {
                // Until its device is reset under it.
                while c.request::<kiseki_proto::GetClock>(&()).is_ok() {
                    clock2.sleep(Duration::from_millis(10));
                }
            })
            .unwrap()
    };
    clock.sleep(Duration::from_millis(20));
    let e = bring_up(
        &mut bus.endpoint(),
        &clock,
        &DiscoveryOptions::default(),
        false,
        |n| Ok(node_link(&clock, &bus, n)),
    )
    .err()
    .unwrap();
    assert!(matches!(e, HostError::BusInUse(_)), "{e}");
    assert!(e.to_string().contains("refusing to reset node ids"), "{e}");
    let e = reset(
        &mut bus.endpoint(),
        &clock,
        &DiscoveryOptions::default(),
        false,
    )
    .unwrap_err();
    assert!(matches!(e, HostError::BusInUse(_)));
    let p = passive(&clock, &bus);
    assert_eq!(p.with_id("a")[0].node, Some(0));
    let w = reset(
        &mut bus.endpoint(),
        &clock,
        &DiscoveryOptions::default(),
        true,
    )
    .unwrap();
    assert!(w.iter().any(|w| w.contains("reset forced")), "{w:?}");
    // The other host's device was reset under it: its requests now fail.
    chatter.join().unwrap();
    a.stop().unwrap();
}

/// Bit-rate derived timeouts scale with the bus.
#[test]
fn timeouts_follow_the_bit_rate() {
    let fast = DiscoveryOptions::for_bitrate(1_000_000, Duration::from_millis(1));
    let slow = DiscoveryOptions::for_bitrate(125_000, Duration::from_millis(1));
    assert!(slow.first_reply > fast.first_reply && slow.quiet > fast.quiet);
    assert!(fast.quiet >= Duration::from_millis(1));
}
