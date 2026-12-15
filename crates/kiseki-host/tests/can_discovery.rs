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
use kiseki_sim::{SimChannelSpec, SimConfig, SimHandle, SimThermalSpec, spawn_can_virtual};
use kiseki_thermal::sensor::{Curve, Divider};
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
    // Heavy, uniform loss (far beyond RX overflow): repeats and more
    // rounds on.
    let lossy = DiscoveryOptions {
        tries: 6,
        confirm: 2,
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
        from != 1 || f.bytes().get(..2) == Some(&[0x82, 0x40][..])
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
/// The passive scan sees one device (their identity replies are bit
/// identical and merge); bring-up's twin check finds them and never
/// assigns the key.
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
    assert_eq!(ids(&p), ["clone", "fine"]);
    let (s, links) = up(&clock, &bus);
    assert_eq!(s.collisions.len(), 1);
    assert_eq!(ids(&s), ["fine"]);
    assert_eq!(links.len(), 1);
    // The clones hold no node id.
    let p = passive(&clock, &bus);
    assert_eq!(p.with_id("clone")[0].node, None);
    for d in [a, b, ok] {
        d.stop().unwrap();
    }
}

fn short_busy() -> DiscoveryOptions {
    DiscoveryOptions {
        busy_wait: Duration::from_secs(1),
        ..DiscoveryOptions::default()
    }
}

/// A live host's devices refuse an unforced reset (device-side guard),
/// also when that host only talks every 250 ms (a faulted host's alive
/// cadence, longer than the host-side courtesy listen); forced, they
/// reset.
#[test]
fn devices_refuse_reset_while_their_host_is_alive() {
    let (clock, bus) = world();
    let a = dev(&clock, &bus, "a", b"1", None);
    let (_s, mut links) = up(&clock, &bus);
    let mut c = Client::new(take(&mut links, 0));
    let chatter = {
        let clock2 = clock.clone();
        clock
            .spawn("other-host", move || {
                while c.request::<kiseki_proto::GetClock>(&()).is_ok() {
                    clock2.sleep(Duration::from_millis(250));
                }
            })
            .unwrap()
    };
    clock.sleep(Duration::from_millis(20));
    for _ in 0..4 {
        let e = bring_up(&mut bus.endpoint(), &clock, &short_busy(), false, |n| {
            Ok(node_link(&clock, &bus, n))
        })
        .err()
        .unwrap();
        assert!(matches!(e, HostError::BusInUse(_)), "{e}");
        assert!(
            e.to_string().contains("refuse") || e.to_string().contains("in use"),
            "{e}"
        );
    }
    let p = passive(&clock, &bus);
    assert_eq!(p.with_id("a")[0].node, Some(0));
    reset(&mut bus.endpoint(), &clock, &short_busy(), true).unwrap();
    let p = passive(&clock, &bus);
    assert_eq!(p.with_id("a")[0].node, None);
    chatter.join().unwrap();
    a.stop().unwrap();
}

/// A fresh host started right after the old one died waits for the
/// devices' host-loss timeout (default 5 s), then brings the bus up.
#[test]
fn fresh_host_waits_for_the_old_hosts_devices_to_time_out() {
    let (clock, bus) = world();
    let a = dev(&clock, &bus, "a", b"1", None);
    let (_s, links) = up(&clock, &bus);
    drop(links); // the old host dies
    let t0 = clock.now();
    let (s, _l) = up(&clock, &bus);
    let waited = clock.elapsed(t0);
    assert_eq!(ids(&s), ["a"]);
    assert!(
        waited >= Duration::from_secs(4) && waited < Duration::from_secs(7),
        "{waited:?}"
    );
    a.stop().unwrap();
}

/// M1: discovery is never host traffic. Repeated passive scans of a bus
/// whose host went silent do not keep the devices' host alive: the
/// host-loss timeout expires on time and an unforced reset is accepted.
#[test]
fn passive_scans_do_not_feed_the_host_loss_timer() {
    let (clock, bus) = world();
    let a = dev(&clock, &bus, "a", b"1", None);
    let (_s, links) = up(&clock, &bus);
    let t_last_host = clock.now();
    drop(links);
    while clock.elapsed(t_last_host) < Duration::from_millis(5600) {
        let p = passive(&clock, &bus);
        assert_eq!(ids(&p), ["a"]);
        clock.sleep(Duration::from_millis(400));
    }
    // 5 s default timeout: expired despite the scans; no busy answer.
    let t0 = clock.now();
    reset(
        &mut bus.endpoint(),
        &clock,
        &DiscoveryOptions {
            busy_wait: Duration::ZERO,
            ..DiscoveryOptions::default()
        },
        false,
    )
    .unwrap();
    assert!(clock.elapsed(t0) < Duration::from_millis(200));
    a.stop().unwrap();
}

/// S1: a device that misses the RESET still holds its node: bring-up sees
/// it (scope "assigned"), resets again, and only then assigns.
#[test]
fn a_lost_reset_is_detected_and_repeated() {
    let (clock, bus) = world();
    let a = dev(&clock, &bus, "a", b"1", None);
    let b = dev(&clock, &bus, "b", b"2", None);
    let (_s, links) = up(&clock, &bus);
    drop(links);
    clock.sleep(Duration::from_secs(6)); // host-loss expired
    // The next RESET towards device b (endpoint 1) is lost once.
    let mut dropped = false;
    bus.set_fault(Some(Box::new(move |f, _, to| {
        let reset = matches!(Msg::from_frame(f), Some(Msg::Reset { .. }));
        if reset && to == 1 && !dropped {
            dropped = true;
            return false;
        }
        true
    })));
    let (s, _l) = up(&clock, &bus);
    assert_eq!(ids(&s), ["a", "b"]);
    let mut nodes: Vec<u8> = s.devices.iter().filter_map(|d| d.node).collect();
    nodes.sort();
    assert_eq!(nodes, [0, 1]);
    // Every RESET lost: an error naming the key, nothing assigned.
    bus.set_fault(Some(Box::new(|f, _, to| {
        !(to == 1 && matches!(Msg::from_frame(f), Some(Msg::Reset { .. })))
    })));
    drop(_l);
    clock.sleep(Duration::from_secs(6));
    let e = bring_up(
        &mut bus.endpoint(),
        &clock,
        &DiscoveryOptions::default(),
        false,
        |n| Ok(node_link(&clock, &bus, n)),
    )
    .err()
    .unwrap();
    assert!(e.to_string().contains("still hold a node id"), "{e}");
    bus.set_fault(None);
    a.stop().unwrap();
    b.stop().unwrap();
}

/// S5: a late identity reply of another device is not taken for this
/// one's (the reply carries its key).
#[test]
fn identity_replies_carry_the_key() {
    let (clock, bus) = world();
    bus.set_latency(Duration::from_millis(3), Duration::from_millis(3));
    let devs: Vec<SimHandle> = (0..4)
        .map(|i| dev(&clock, &bus, &format!("d{i}"), &[i], None))
        .collect();
    let opts = DiscoveryOptions {
        identify_timeout: Duration::from_millis(2),
        ..DiscoveryOptions::for_bitrate(1_000_000, Duration::from_millis(8))
    };
    let s = passive_scan(&mut bus.endpoint(), &clock, &opts).unwrap();
    for d in &s.devices {
        if let Ok(i) = &d.identity {
            let want = kiseki_proto::identity::discovery_key(
                &[i.device_id.as_str()[1..].parse::<u8>().unwrap()],
                &i.device_id,
            );
            assert_eq!(d.key, want, "identity of another device taken");
        }
    }
    for d in devs {
        d.stop().unwrap();
    }
}

/// Scan and bring-up times in virtual time (printed for the docs).
#[test]
fn timing_report() {
    for bitrate in [1_000_000u32, 250_000] {
        for n in [1usize, 4, 30, 64] {
            let clock = World::new(3);
            let bus = MemCanBus::new(&clock, 3);
            // One frame time per delivery: the bus is the bottleneck.
            let frame = Duration::from_nanos(135 * 1_000_000_000 / u64::from(bitrate));
            bus.set_latency(frame, Duration::ZERO);
            let devs: Vec<SimHandle> = (0..n)
                .map(|i| {
                    dev(
                        &clock,
                        &bus,
                        &format!("d{i}"),
                        &(i as u32).to_le_bytes(),
                        None,
                    )
                })
                .collect();
            let opts = DiscoveryOptions::for_bitrate(bitrate, Duration::from_millis(1));
            let t0 = clock.now();
            let s = passive_scan(&mut bus.endpoint(), &clock, &opts).unwrap();
            let passive_t = clock.elapsed(t0);
            assert_eq!(s.devices.len(), n);
            let t0 = clock.now();
            let (s, links) = bring_up(&mut bus.endpoint(), &clock, &opts, false, |k| {
                let (tx, rx) = node_ids(k);
                Ok(CanLink::with_clock(bus.endpoint(), tx, rx, clock.clone()))
            })
            .unwrap();
            let up_t = clock.elapsed(t0);
            assert_eq!(s.devices.len(), n.min(64));
            println!(
                "TIMING {bitrate} bit/s, {n} devices: passive {:.0} ms, bring-up {:.0} ms",
                passive_t.as_secs_f64() * 1e3,
                up_t.as_secs_f64() * 1e3
            );
            if n <= 6 && bitrate == 1_000_000 {
                assert!(up_t < Duration::from_millis(500), "{up_t:?}");
            }
            drop(links);
            for d in devs {
                d.stop().unwrap();
            }
        }
    }
}

/// Bit-rate derived timeouts scale with the bus.
#[test]
fn timeouts_follow_the_bit_rate() {
    let fast = DiscoveryOptions::for_bitrate(1_000_000, Duration::from_millis(1));
    let slow = DiscoveryOptions::for_bitrate(125_000, Duration::from_millis(1));
    assert!(slow.first_reply > fast.first_reply && slow.quiet > fast.quiet);
    assert!(fast.quiet >= Duration::from_millis(1));
}

/// Default options, one lost search reply of one of two siblings: the
/// second walk finds the device and says so (no silent miss), in both the
/// passive scan and bring-up.
#[test]
fn one_lost_search_reply_is_not_a_silent_miss() {
    for passive_mode in [true, false] {
        let (clock, bus) = world();
        let a = dev(&clock, &bus, "a", b"1", Some(0x1100_0000_0000));
        let b = dev(&clock, &bus, "b", b"2", Some(0x1200_0000_0000));
        // The first k=1 answer of device b (nibble 2 on 0x7D2) is lost.
        let mut lost = false;
        // Endpoints 0, 1: the devices; the host's are later ones.
        bus.set_fault(Some(Box::new(move |f, from, to| {
            if from == 1 && to >= 2 && f.id == 0x7d2 && f.data[1] & 0x0f == 1 && !lost {
                lost = true;
                return false;
            }
            true
        })));
        let s = if passive_mode {
            passive(&clock, &bus)
        } else {
            up(&clock, &bus).0
        };
        assert_eq!(ids(&s), ["a", "b"], "{:?}", s.warnings);
        assert!(
            s.warnings.iter().any(|w| w.contains("missed")),
            "{:?}",
            s.warnings
        );
        a.stop().unwrap();
        b.stop().unwrap();
    }
}

/// An `ASSIGN` of a different node id to a node whose host is alive and
/// driving it is "forgotten, then assigned" (`Device::host_link_lost`):
/// the running stream stops at once, the old node id goes silent, and the
/// new id answers with `HostLost` latched (fresh framing).
#[test]
fn assign_of_another_id_to_a_live_node_ends_its_session() {
    use kiseki_host::motion::segment_from_poly;
    use kiseki_proto::{FaultCode, GetClock, StartStream, StreamStart};
    let (clock, bus) = world();
    let a = dev(&clock, &bus, "a", b"1", None);
    let (s, mut links) = up(&clock, &bus);
    let key = s.devices[0].key;
    let mut c = Client::new(take(&mut links, 0));
    let caps = c.identify().unwrap().caps;
    kiseki_host::tmc2209::setup_all(&mut c, &kiseki_host::tmc2209::Settings::new(0.11, 0.5))
        .unwrap();
    for m in 0..caps.motors {
        assert!(c.enable_motor(m, true).unwrap().enabled);
    }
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
    assert!(r.is_ok(), "{r:?}");
    let t0 = clock.now();
    while a.outputs().steps[0] < 50 {
        assert!(clock.elapsed(t0) < Duration::from_secs(1), "never moved");
        clock.sleep(Duration::from_millis(1));
    }
    // A second host assigns node 5 to our key while host 1 is live.
    let mut h2 = bus.endpoint();
    h2.try_send_frame(&Msg::Assign { node: 5, key }.to_frame())
        .unwrap();
    clock.sleep(Duration::from_millis(2));
    let s0 = a.outputs().steps[0];
    clock.sleep(Duration::from_millis(50));
    assert_eq!(a.outputs().steps[0], s0, "motion did not stop");
    // Node 0 is gone; node 5 answers with a fresh framing.
    assert!(c.request::<GetClock>(&()).is_err());
    let p = passive(&clock, &bus);
    assert_eq!(p.with_id("a")[0].node, Some(5));
    let mut c5 = Client::new(node_link(&clock, &bus, 5));
    c5.identify().unwrap();
    let f = c5.clear_fault().unwrap().unwrap();
    assert_eq!(f.code, FaultCode::HostLost);
    a.stop().unwrap();
}

/// `ks-device --can IF --id ID bootloader`: the bootloader request reaches
/// a CAN device by device id (after bring-up), is accepted, and the device
/// then leaves the bus (the simulated "reset into the bootloader").
#[test]
fn bootloader_enter_over_can_by_device_id() {
    use kiseki_proto::{BOOTLOADER_MAGIC, BootloaderEnter, BootloaderEnterEp, BootloaderKind};
    let (clock, bus) = world();
    let a = dev(&clock, &bus, "a", b"1", None);
    let b = dev(&clock, &bus, "b", b"2", None);
    let (s, mut links) = up(&clock, &bus);
    let node = s.with_id("b")[0].node.unwrap();
    let mut c = Client::new(take(&mut links, node));
    let ack = c
        .request::<BootloaderEnterEp>(&BootloaderEnter {
            magic: BOOTLOADER_MAGIC,
        })
        .unwrap()
        .unwrap();
    assert_eq!(ack.kind, BootloaderKind::Simulated);
    clock.sleep(Duration::from_millis(500));
    let p = passive(&clock, &bus);
    assert_eq!(ids(&p), ["a"]);
    a.stop().unwrap();
    let _ = b.stop();
}

/// A device with one thermistor channel (ambient): it sends a thermal
/// report on its node id every 250 ms while it counts its host alive.
fn thermal_dev(clock: &Clock, bus: &MemCanBus, id: &str, uid: &[u8]) -> SimHandle {
    let mut c = sim(id, uid, None);
    c.thermal = SimThermalSpec {
        channels: vec![SimChannelSpec {
            divider: Divider {
                curve: Curve::builtin("epcos-b57560g104f").unwrap(),
                pullup: 4700.0,
                series: 0.0,
                bits: 12,
                oversample: 16,
            },
            plant: None,
        }],
        ..SimThermalSpec::default()
    };
    spawn_can_virtual(bus.endpoint(), clock, c)
}

/// Bring the bus up and make the session on node 0 heard (a lifeline),
/// so the device sends its thermal reports; returns the session's client.
fn up_with_session(clock: &Clock, bus: &MemCanBus) -> Client<CanLink<MemBusEnd>> {
    let (s, mut links) = up(clock, bus);
    assert_eq!(s.with_id("a")[0].node, Some(0));
    let mut c = Client::new(take(&mut links, 0));
    c.set_session(true);
    c.clock_sample().unwrap();
    c
}

/// Wait until the device on node 0 sends on its node id (a report), then
/// `after` more: the next report (250 ms period) falls `250 ms - after`
/// later.
fn sync_to_report(clock: &Clock, bus: &MemCanBus, after: Duration) {
    let dev_id = node_ids(0).1;
    let mut h = bus.endpoint();
    let t0 = clock.now();
    loop {
        assert!(
            clock.elapsed(t0) < Duration::from_secs(1),
            "no report from the device on its node id"
        );
        if let Some(f) =
            kiseki_link::mem::BlockingCanIo::recv_frame_timeout(&mut h, Duration::from_millis(10))
                .unwrap()
            && f.id == dev_id
        {
            break;
        }
    }
    clock.sleep(after);
}

/// K-638: the host closes its session (a daemon's reload, reconnect or
/// restart) and brings the bus up again at once. Its device still counts
/// it alive and sends its reports on its node id during the courtesy
/// listen: they are not another host. The bring-up waits for the
/// device's host-loss timeout (busy answers), then succeeds.
#[test]
fn a_new_bring_up_right_after_a_session_ends_is_not_refused() {
    let (clock, bus) = world();
    let a = thermal_dev(&clock, &bus, "a", b"1");
    let c = up_with_session(&clock, &bus);
    // A report lands inside the 50 ms listen (it starts after `after`).
    sync_to_report(&clock, &bus, Duration::from_millis(220));
    drop(c); // the session ends
    let t0 = clock.now();
    let r = bring_up(
        &mut bus.endpoint(),
        &clock,
        &DiscoveryOptions::default(),
        false,
        |n| Ok(node_link(&clock, &bus, n)),
    );
    let waited = clock.elapsed(t0);
    let (s, _l) = r.unwrap();
    assert_eq!(ids(&s), ["a"]);
    // Waited for the host-loss timeout (5 s from the last session message).
    assert!(
        waited >= Duration::from_secs(4) && waited < Duration::from_secs(7),
        "{waited:?}"
    );
    a.stop().unwrap();
}

/// K-638 (review finding 1): the closed session had set a longer
/// host-loss timeout (10 s) than the new bring-up's config (5 s). The
/// daemon bounds the wait by the larger of the two (+ 2 s = 12 s): the
/// reload comes up after the 10 s, it is not refused as "another host".
#[test]
fn a_reload_after_a_longer_timeout_waits_for_it() {
    let (clock, bus) = world();
    let a = thermal_dev(&clock, &bus, "a", b"1");
    let mut c = up_with_session(&clock, &bus);
    c.host_timeout(Some(kiseki_proto::HostTimeout::Millis(10_000)))
        .unwrap();
    c.clock_sample().unwrap();
    drop(c);
    let t0 = clock.now();
    let r = bring_up(
        &mut bus.endpoint(),
        &clock,
        &DiscoveryOptions {
            busy_wait: Duration::from_secs(12),
            ..DiscoveryOptions::default()
        },
        false,
        |n| Ok(node_link(&clock, &bus, n)),
    );
    let waited = clock.elapsed(t0);
    let (s, _l) = r.unwrap();
    assert_eq!(ids(&s), ["a"]);
    assert!(
        waited >= Duration::from_secs(9) && waited < Duration::from_secs(12),
        "{waited:?}"
    );
    a.stop().unwrap();
}

/// K-638 (finding 2): the bring-up says it waits for the devices' previous
/// host, and when that ends.
#[test]
fn the_wait_for_the_previous_host_is_reported() {
    let (clock, bus) = world();
    let a = thermal_dev(&clock, &bus, "a", b"1");
    let c = up_with_session(&clock, &bus);
    drop(c);
    let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let l2 = lines.clone();
    let opts = DiscoveryOptions {
        progress: Some(kiseki_host::can_discovery::Progress::new(move |m| {
            l2.lock().unwrap().push(m.to_string());
        })),
        ..DiscoveryOptions::default()
    };
    let (s, _l) = bring_up(&mut bus.endpoint(), &clock, &opts, false, |n| {
        Ok(node_link(&clock, &bus, n))
    })
    .unwrap();
    assert_eq!(ids(&s), ["a"]);
    let lines = lines.lock().unwrap();
    assert!(
        lines
            .first()
            .is_some_and(|l| l.contains("waiting for their host-loss timeout")),
        "{lines:?}"
    );
    assert!(
        lines
            .last()
            .is_some_and(|l| l.contains("previous host is gone")),
        "{lines:?}"
    );
    a.stop().unwrap();
}

/// K-638, the other side: a host that is alive and talking on its node
/// ids is still refused by the courtesy listen at once (its device's
/// reports there too), and its device keeps its node id.
#[test]
fn another_live_host_on_the_bus_is_still_refused() {
    let (clock, bus) = world();
    let a = thermal_dev(&clock, &bus, "a", b"1");
    let mut c = up_with_session(&clock, &bus);
    let chatter = {
        let clock2 = clock.clone();
        clock
            .spawn("other-host", move || {
                for _ in 0..100 {
                    if c.clock_sample().is_err() {
                        break;
                    }
                    clock2.sleep(Duration::from_millis(20));
                }
            })
            .unwrap()
    };
    clock.sleep(Duration::from_millis(30));
    let t0 = clock.now();
    let e = bring_up(
        &mut bus.endpoint(),
        &clock,
        &DiscoveryOptions::default(),
        false,
        |n| Ok(node_link(&clock, &bus, n)),
    )
    .err()
    .unwrap();
    assert!(clock.elapsed(t0) < Duration::from_millis(100));
    assert!(
        e.to_string().contains("the CAN bus is in use (")
            && e.to_string().contains("from a host on node ids"),
        "{e}"
    );
    let p = passive(&clock, &bus);
    assert_eq!(p.with_id("a")[0].node, Some(0));
    chatter.join().unwrap();
    a.stop().unwrap();
}
