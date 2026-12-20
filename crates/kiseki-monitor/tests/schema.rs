// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The web UI's typed model of the stream (`web/src/lib/telemetry/types.ts`)
//! is checked against these Rust types through a fixture:
//!
//! 1. This test builds one record of each kind with **every field set**
//!    (every `Option` is `Some`, every list non-empty), written as struct
//!    literals without `..Default::default()`, so adding, removing or
//!    renaming a field in `kiseki-telemetry` stops this file compiling.
//! 2. It compares their JSON with the committed
//!    `web/src/lib/telemetry/fixture.json` and fails on any difference
//!    (`KISEKI_UPDATE_FIXTURE=1 cargo test -p kiseki-monitor --test schema`
//!    rewrites it).
//! 3. On the web side, `npm run check` (TypeScript) asserts that the deep
//!    key set and leaf types of the fixture equal those of the TypeScript
//!    types (`web/src/lib/telemetry/schema-check.ts`), so the TypeScript
//!    model cannot drift from the fixture, and `npm test` parses it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_telemetry::*;
use std::path::PathBuf;

fn fixture() -> serde_json::Value {
    let hello = Hello {
        format: FORMAT,
        source: "ks 0.1.0".into(),
        printer: "fixture".into(),
        virtual_time: true,
        interval_s: 0.05,
        min_queue_time_s: 0.25,
        max_planned_ahead_s: 2.0,
        horizon_s: 0.5,
        devices: vec![DeviceInfo {
            name: "main".into(),
            board: "btt-octopus-v1.1-h723".into(),
            link: "usb".into(),
            queue_depth: 64,
            motion_hz: 25_000.0,
            seg_rate_queue_per_s: Some(256.0),
            seg_rate_link_per_s: Some(4000.0),
            motors: vec![MotorInfo {
                name: "stepper_x".into(),
                index: 0,
                usteps_per_mm: 80.0,
            }],
        }],
        heaters: vec!["extruder".into()],
        fans: vec!["part".into()],
        fan_heaters: vec![Some("extruder".into())],
        load_cells: vec![LoadCellInfo {
            name: "nozzle".into(),
            device: "main".into(),
            rate_sps: 80,
            threshold: 4000,
            direction: "positive".into(),
        }],
    };
    let snap = Snapshot {
        seq: 7,
        t_s: 1.25,
        print_time_s: Some(3.5),
        state: "ready (motors enabled)".into(),
        job: Some(JobSnap {
            name: "test.gcode".into(),
            state: "printing".into(),
            line: 120,
            total_lines: Some(9000),
            layer: Some(2),
            progress: Some(0.1),
            z_mm: Some(0.4),
            elapsed_s: 30.0,
            paused_s: 0.0,
            remaining_s: Some(270.0),
            waiting: Some("heating extruder".into()),
        }),
        motion: MotionSnap {
            idle: false,
            ahead_s: 1.5,
            pending: 3,
            window: 40,
            toolhead_mm: [Some(10.0), Some(20.0), Some(0.4)],
            extruder_mm: Some(5.5),
            speed_mm_s: Some(120.0),
            moves: 900,
            runs: 2,
            planned_s: 60.0,
            segments: 12_000,
            segments_per_s: Some(800.0),
            merged_share: Some(0.3),
            last_fault: Some("none".into()),
            pass_max_us: Some(900.0),
            wake_late_max_us: Some(150.0),
        },
        devices: vec![DeviceSnap {
            queued_s: Some(0.4),
            min_queued_s: Some(0.3),
            queued_min_interval_s: Some(0.35),
            below_guarantee_s: 0.0,
            segments: 6000,
            segments_per_s: Some(400.0),
            link: LinkSnap {
                tx_msgs: 100,
                tx_bytes: 9000,
                rx_msgs: 90,
                rx_bytes: 3000,
                tx_bytes_per_s: Some(20_000.0),
                rx_bytes_per_s: Some(4000.0),
                tx_msgs_per_s: Some(200.0),
                rx_msgs_per_s: Some(150.0),
                prio_written: 4,
                prio_failed: 0,
                alive_dropped: 0,
                stop_dropped: 0,
                prio_max_wait_s: 0.001,
                inbox_dropped: 0,
                failed: Some("link down".into()),
                send_us: Some(300.0),
                send_max_us: Some(120.0),
                tx_timeouts: Some(0),
                rx_gap_max_us: Some(1200.0),
                prio_write_max_us: Some(90.0),
                alive_in_gap_max_us: Some(11_000.0),
                alive_write_gap_max_us: Some(11_500.0),
                alive_latency_max_us: Some(550.0),
            },
            device_link: Some(DeviceLinkSnap {
                age_s: 2.5,
                line_overrun: 1,
                line_framing: 2,
                line_noise: 3,
                line_parity: 0,
                rx_overruns: 0,
                frames_dropped: 4,
                rx_bad: 0,
                alive_unmatched: 0,
                rx_gap_max_ms: 1.5,
            }),
            clock: ClockSnap {
                ppm: 12.5,
                uncertainty_us: Some(3.0),
                samples: 40,
                rtt_us: Some(250.0),
                min_rtt_us: Some(200.0),
            },
            motors: vec![MotorSnap {
                outstanding: Some(30),
                credit: Some(34),
                waiting: Some(2),
                usteps: -1600,
                steps_per_s: Some(-9600.0),
            }],
            inflight: Some(12),
            inflight_max_interval: Some(20),
        }],
        relay: RelaySnap {
            stops: 1,
            alive_forwarded: 20,
        },
        heaters: vec![HeaterSnap {
            temp_c: Some(215.0),
            target_c: 220.0,
            duty: 0.4,
        }],
        fans: vec![FanSnap {
            duty: 0.5,
            set_duty: Some(0.5),
            forced: false,
        }],
        tap: TapSnap {
            hold_us: 8.0,
            hold_max_us: 40.0,
            clients: 1,
        },
    };
    let event = Event {
        t_s: 1.0,
        level: "warn".into(),
        source: "device 0".into(),
        message: "below the guarantee".into(),
    };
    let load_cell = LoadCellRec {
        t_s: 1.3,
        name: "nozzle".into(),
        sample_t_s: vec![1.2625, 1.275],
        ticks: vec![4_294_967_400, 4_294_967_500],
        counts: vec![Some(-1200), None],
        dropped: 0,
        marks_dropped: 0,
        marks: vec![LoadCellMark {
            t_s: 1.27,
            kind: "tare".into(),
            counts: Some(-1180),
        }],
    };
    // The monitor's own record (kiseki-monitor, not the tap).
    let monitor = kiseki_monitor::feed::MonitorStatus {
        mode: "live".into(),
        status: "connected to /run/kiseki-telemetry.sock".into(),
        ended: false,
        session: 2,
        dropped: 0,
    };
    serde_json::json!({
        "format": FORMAT,
        "monitor": serde_json::from_str::<serde_json::Value>(&monitor.to_line()).unwrap(),
        "hello": serde_json::to_value(Record::Hello(hello)).unwrap(),
        "snap": serde_json::to_value(Record::Snap(snap)).unwrap(),
        "event": serde_json::to_value(Record::Event(event)).unwrap(),
        "load_cell": serde_json::to_value(Record::LoadCell(load_cell)).unwrap(),
        "backlog_end": serde_json::to_value(Record::BacklogEnd).unwrap(),
    })
}

#[test]
fn web_fixture_matches_the_rust_types() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../web/src/lib/telemetry/fixture.json");
    let want = serde_json::to_string_pretty(&fixture()).unwrap() + "\n";
    if std::env::var_os("KISEKI_UPDATE_FIXTURE").is_some() {
        std::fs::write(&path, &want).unwrap();
        return;
    }
    let have = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        have == want,
        "{} is out of date with kiseki-telemetry: rerun with KISEKI_UPDATE_FIXTURE=1, then update web/src/lib/telemetry/types.ts until `npm run check` passes",
        path.display()
    );
}
