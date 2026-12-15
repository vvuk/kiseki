// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! End-to-end over the stream framing: host `SerialLink` opens a pty by path,
//! the simulated device serves the other end, as with a USB CDC-ACM device.
// Real-time test (see docs/development.md, "Time in tests").
#![allow(clippy::disallowed_methods)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_host::{Client, clock::ClockModel, dynamic};
use kiseki_link::serial::{SERIAL_MTU, SerialLink};
use kiseki_proto::schema_file::SchemaFile;
use kiseki_proto::*;
use kiseki_sim::{SimConfig, spawn_pty};
use std::time::Instant;

#[test]
fn identify_clock_and_call_over_a_pty() {
    // Never the system lock directory (review finding 4 of ksk-67fo).
    kiseki_link::owner::private_lock_dir_for_tests();
    let sim = spawn_pty(SimConfig::default()).unwrap();
    let mut c = Client::new(SerialLink::open(&sim.path).unwrap());
    let info = c.identify().unwrap();
    assert_eq!(info.schema_hash, SCHEMA_HASH);
    assert_eq!(info.link, LinkKind::Virtual);
    // The device's receive limit (its link MTU, SERIAL_MTU on this side too)
    // bounds what the client sends.
    assert_eq!(usize::from(info.caps.max_message), SERIAL_MTU);
    assert_eq!(c.max_message(), SERIAL_MTU);

    let mut m = ClockModel::new(info.caps.tick_rate_hz, &kiseki_host::Clock::real());
    for _ in 0..30 {
        let t0 = Instant::now();
        let s = c.request::<GetClock>(&()).unwrap();
        m.add(t0, s.tick, Instant::now());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // Loose bound: parallel tests load the machine; this checks the tick
    // rate and the sample path, not the estimator.
    assert!((m.ppm() - 75.0).abs() < 2000.0, "ppm {}", m.ppm());

    let dir = std::env::temp_dir().join(format!("kiseki-schema-pty-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(SchemaFile::file_name(SCHEMA_HASH)),
        SchemaFile::current().to_json().unwrap(),
    )
    .unwrap();
    let schema = kiseki_host::load_schema(&dir, info.schema_hash).unwrap();
    let v = dynamic::call(
        &mut c,
        &schema,
        "kiseki/motion/pos",
        &serde_json::json!({"motor": 9}),
    )
    .unwrap();
    assert_eq!(v, serde_json::json!({"Err": "NoSuchMotor"}));
    std::fs::remove_dir_all(&dir).ok();

    let stats = c.link().stats();
    assert_eq!(stats.crc + stats.malformed + stats.overflow, 0);
    drop(c);
    sim.handle.stop().unwrap();
}

/// Replies queued by the device for an earlier session (port closed, host
/// restarted) must not be taken as answers in the next session, whose
/// sequence numbers may be the same.
#[test]
fn stale_replies_from_an_earlier_session_are_ignored() {
    // Never the system lock directory (review finding 4 of ksk-67fo).
    kiseki_link::owner::private_lock_dir_for_tests();
    use kiseki_link::Link;
    use serialport::SerialPort as _;
    let (master, slave) = serialport::TTYPort::pair().unwrap();
    let path = slave.name().unwrap();
    // The client opens the port first; then stale replies arrive, as when a
    // device flushes its queue to a new host session.
    let mut c = Client::new(SerialLink::open(&path).unwrap());
    let mut dev = SerialLink::new(master).unwrap();
    let mut buf = [0u8; 64];
    for seq in 0..=255u8 {
        let n = encode(
            &mut buf,
            GetClock::RESP_ID,
            seq,
            &ClockSample { tick: 0xDEAD },
        )
        .unwrap();
        dev.send(&buf[..n]).unwrap();
        let bogus = DeviceInfo {
            schema_hash: 1,
            protocol_version: 0,
            board_hash: 0,
            link: LinkKind::Usb,
            caps: Capabilities {
                tick_rate_hz: 1,
                motion_tick_ticks: 1,
                max_segment_order: 0,
                motors: 0,
                queue_depth: 2,
                pins: 0,
                pin_schedule_depth: 0,
                sensors: 0,
                inputs: 0,
                groups: 0,
                max_message: 64,
                max_steps_per_tick: 8,
                unavailable_motors: 0,
                sensor_dma_shared: false,
            },
            uid_hash: 0,
        };
        let n = encode(&mut buf, Describe::RESP_ID, seq, &bogus).unwrap();
        dev.send(&buf[..n]).unwrap();
        let stale = Identity {
            protocol_version: 0,
            schema_hash: 1,
            build_hash: 0,
            device_id: DeviceId::new("stale").unwrap(),
            firmware: FirmwareVersion::default(),
            image_id: kiseki_proto::ImageId::NONE,
        };
        let n = encode(&mut buf, Identify::RESP_ID, seq, &stale).unwrap();
        dev.send(&buf[..n]).unwrap();
    }
    // Now the real device starts serving the same pty.
    let sim = kiseki_sim::spawn(dev, SimConfig::default());
    let info = c.identify().unwrap();
    assert_eq!(info.schema_hash, SCHEMA_HASH);
    for _ in 0..20 {
        assert_ne!(c.request::<GetClock>(&()).unwrap().tick, 0xDEAD);
    }
    drop(c);
    drop(slave);
    let _ = sim.stop();
}

/// The client's event queue is bounded.
#[test]
fn event_queue_is_bounded() {
    // Never the system lock directory (review finding 4 of ksk-67fo).
    kiseki_link::owner::private_lock_dir_for_tests();
    use kiseki_link::Link;
    let (a, mut b) = kiseki_link::mem::link_pair(255);
    let mut c = Client::new(a);
    let mut buf = [0u8; 64];
    let extra = 100;
    for i in 0..kiseki_host::MAX_EVENTS + extra {
        let n = encode(
            &mut buf,
            GetClock::RESP_ID,
            i as u8,
            &ClockSample { tick: 1 },
        )
        .unwrap();
        b.send(&buf[..n]).unwrap();
    }
    c.pump(std::time::Duration::from_millis(100)).unwrap();
    assert_eq!(c.drain_events().len(), kiseki_host::MAX_EVENTS);
    assert_eq!(c.events_dropped(), extra as u64);
}
