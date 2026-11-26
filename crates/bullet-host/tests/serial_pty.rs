// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! End-to-end over the stream framing: host `SerialLink` opens a pty by path,
//! the simulated device serves the other end, as with a USB CDC-ACM device.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use bullet_host::{Client, clock::ClockModel, dynamic};
use bullet_link::serial::{SERIAL_MTU, SerialLink};
use bullet_proto::schema_file::SchemaFile;
use bullet_proto::*;
use bullet_sim::{SimConfig, spawn_pty};
use std::time::Instant;

#[test]
fn identify_clock_and_call_over_a_pty() {
    let sim = spawn_pty(SimConfig::default()).unwrap();
    let mut c = Client::new(SerialLink::open(&sim.path).unwrap());
    let info = c.identify().unwrap();
    assert_eq!(info.schema_hash, SCHEMA_HASH);
    assert_eq!(info.link, LinkKind::Virtual);
    // The device's receive limit (its link MTU, SERIAL_MTU on this side too)
    // bounds what the client sends.
    assert_eq!(usize::from(info.caps.max_message), SERIAL_MTU);
    assert_eq!(c.max_message(), SERIAL_MTU);

    let mut m = ClockModel::new(info.caps.tick_rate_hz);
    for _ in 0..30 {
        let t0 = Instant::now();
        let s = c.request::<GetClock>(&()).unwrap();
        m.add(t0, s.tick, Instant::now());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // Loose bound: parallel tests load the machine; this checks the tick
    // rate and the sample path, not the estimator.
    assert!((m.ppm() - 75.0).abs() < 2000.0, "ppm {}", m.ppm());

    let dir = std::env::temp_dir().join(format!("bullet-schema-pty-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(SchemaFile::file_name(SCHEMA_HASH)),
        SchemaFile::current().to_json().unwrap(),
    )
    .unwrap();
    let schema = bullet_host::load_schema(&dir, info.schema_hash).unwrap();
    let v = dynamic::call(
        &mut c,
        &schema,
        "bullet/motion/pos",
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
