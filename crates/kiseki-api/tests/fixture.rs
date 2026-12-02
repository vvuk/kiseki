// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The web UI's typed model of the API (`web/src/lib/api/types.ts`) is
//! checked against these Rust types through a fixture, the way the
//! telemetry types are (`crates/kiseki-monitor/tests/schema.rs`):
//!
//! 1. This test builds the hello, one request and one result per method,
//!    an error response and one notification per topic with **every field
//!    set** (every `Option` is `Some`, every list non-empty; `ext` stays
//!    empty: its content is not typed), written as struct literals without
//!    `..Default::default()`, so a field added, removed or renamed in
//!    `kiseki-api` stops this file compiling.
//! 2. It compares their JSON with the committed
//!    `web/src/lib/api/fixture.json` and fails on any difference
//!    (`KISEKI_UPDATE_FIXTURE=1 cargo test -p kiseki-api --test fixture`
//!    rewrites it).
//! 3. On the web side `npm run check` asserts that the deep key set and
//!    leaf types of the fixture equal those of the TypeScript types
//!    (`web/src/lib/api/schema-check.ts`), and `npm test` parses it.
//! 4. Enum values: the fixture's `enums` lists every variant of every
//!    string enum (see [`enums`]); `npm test` (`schema.test.ts`) asserts
//!    each list equals the TypeScript union's value list, and that every
//!    enum-typed value elsewhere in the fixture is one of them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::*;
use serde_json::{Value, json};
use std::path::PathBuf;

fn job_status() -> JobStatus {
    JobStatus {
        name: "benchy.gcode".into(),
        state: "failed".into(),
        reason: Some("line 12: cold extrusion".into()),
        line: 120,
        read_line: 150,
        total_lines: Some(9000),
        bytes: 4096,
        total_bytes: Some(300_000),
        layer: Some(2),
        progress: Some(0.1),
        z_mm: Some(0.4),
        elapsed_s: 30.5,
        paused_s: 1.5,
        remaining_s: Some(270.5),
        waiting: Some("hotend".into()),
    }
}

fn state() -> StateDoc {
    StateDoc {
        summary: Summary::Printing,
        t_s: 12.5,
        config: ConfigState {
            ok: true,
            file: "printers/trident.kdl".into(),
            errors: vec!["printers/trident.kdl:3:1: warning: example".into()],
        },
        session: Session::Up,
        last_error: Some("device `main` does not answer".into()),
        machine: Some(MachineState {
            state: "faulted".into(),
            reason: Some("emergency stop (api)".into()),
            homed: [true, true, false],
            position: [Some(10.5), Some(20.5), Some(0.5)],
            release_in_s: Some(590.5),
            fault_released: false,
            devices: vec![DeviceState {
                name: "main".into(),
                board: "btt-skr-mini-e3-v3".into(),
                link_failed: Some("link lost".into()),
            }],
            lock_hold_max_s: 0.25,
        }),
        machine_age_s: 0.5,
        heaters: vec![HeaterState {
            name: "hotend".into(),
            temp: Some(204.5),
            target: 205.5,
            duty: 0.5,
        }],
        fans: vec![FanState {
            name: "part".into(),
            duty: 0.5,
        }],
        job: Some(job_status()),
        last_job: Some(JobReport {
            status: job_status(),
            output: vec!["X:1.000 Y:2.000".into()],
        }),
        queue: QueueState {
            running: Some("job.start".into()),
            pending: 1,
        },
        ext: Default::default(),
    }
}

fn error() -> ApiError {
    ApiError {
        code: ErrorCode::State,
        message: "printing".into(),
        summary: Some(Summary::Printing),
    }
}

/// Every variant of every enum that crosses the wire as a string. The
/// `match` in each has no wildcard: a variant added in `kiseki-api` stops
/// this file compiling until it is listed.
fn enums() -> Value {
    let summary = [
        Summary::ConfigError,
        Summary::NoDevice,
        Summary::Connecting,
        Summary::Idle,
        Summary::Printing,
        Summary::Paused,
        Summary::Faulted,
        Summary::Shutdown,
    ];
    for v in &summary {
        match v {
            Summary::ConfigError
            | Summary::NoDevice
            | Summary::Connecting
            | Summary::Idle
            | Summary::Printing
            | Summary::Paused
            | Summary::Faulted
            | Summary::Shutdown => {}
        }
    }
    let error_code = [
        ErrorCode::BadRequest,
        ErrorCode::UnknownMethod,
        ErrorCode::State,
        ErrorCode::Refused,
        ErrorCode::Fault,
        ErrorCode::Busy,
        ErrorCode::Cancelled,
        ErrorCode::NotFound,
        ErrorCode::Io,
        ErrorCode::TooLarge,
    ];
    for v in &error_code {
        match v {
            ErrorCode::BadRequest
            | ErrorCode::UnknownMethod
            | ErrorCode::State
            | ErrorCode::Refused
            | ErrorCode::Fault
            | ErrorCode::Busy
            | ErrorCode::Cancelled
            | ErrorCode::NotFound
            | ErrorCode::Io
            | ErrorCode::TooLarge => {}
        }
    }
    for v in &TOPICS {
        match v {
            Topic::State | Topic::Event | Topic::Console | Topic::Job => {}
        }
    }
    let session = [
        Session::None,
        Session::Connecting,
        Session::Up,
        Session::Closing,
    ];
    for v in &session {
        match v {
            Session::None | Session::Connecting | Session::Up | Session::Closing => {}
        }
    }
    let level = [Level::Info, Level::Warn, Level::Error];
    for v in &level {
        match v {
            Level::Info | Level::Warn | Level::Error => {}
        }
    }
    let reload = [
        ReloadOutcome::Unchanged,
        ReloadOutcome::Invalid,
        ReloadOutcome::Reloaded,
    ];
    for v in &reload {
        match v {
            ReloadOutcome::Unchanged | ReloadOutcome::Invalid | ReloadOutcome::Reloaded => {}
        }
    }
    let abort = [
        AbortEffect::Nothing,
        AbortEffect::Signalled,
        AbortEffect::NotAbortable,
    ];
    for v in &abort {
        match v {
            AbortEffect::Nothing | AbortEffect::Signalled | AbortEffect::NotAbortable => {}
        }
    }
    json!({
        "summary": summary,
        "reload_outcome": reload,
        "abort_effect": abort,
        "error_code": error_code,
        "topic": TOPICS,
        "session": session,
        "level": level,
    })
}

fn fixture() -> Value {
    let calls = [
        Call::StateGet,
        Call::Subscribe(TopicsParams {
            topics: TOPICS.to_vec(),
        }),
        Call::Unsubscribe(TopicsParams {
            topics: vec![Topic::Job],
        }),
        Call::FilesList,
        Call::GcodeRun(GcodeRunParams {
            line: "G28 X".into(),
        }),
        Call::MachineHome(HomeParams {
            axes: vec!["x".into(), "y".into()],
        }),
        Call::MachineEnable,
        Call::MachineDisable,
        Call::MachineRecover,
        Call::SessionReconnect,
        Call::JobStart(JobStartParams {
            file: "benchy.gcode".into(),
        }),
        Call::JobPause,
        Call::JobResume,
        Call::JobCancel,
        Call::Estop,
        Call::ConfigReload,
        Call::MachineAbort,
        Call::QueueClear,
        Call::LogGet(LogGetParams {
            after: Some(2),
            limit: Some(50),
        }),
        Call::FilesDelete(FilesDeleteParams {
            name: "benchy.gcode".into(),
        }),
    ];
    let output = OutputResult {
        output: vec!["X:1.000 Y:2.000 Z:3.000 E:0.000".into()],
        machine: "ready (motors enabled)".into(),
    };
    let topics = TopicsResult {
        topics: TOPICS.to_vec(),
    };
    let mut requests = serde_json::Map::new();
    let mut results = serde_json::Map::new();
    for (i, c) in calls.iter().enumerate() {
        let result = match c {
            Call::StateGet => serde_json::to_value(state()),
            Call::Subscribe(_) | Call::Unsubscribe(_) => serde_json::to_value(&topics),
            Call::FilesList => serde_json::to_value(FilesResult {
                dir: "/var/lib/kiseki/trident/gcode".into(),
                files: vec![FileInfo {
                    name: "benchy.gcode".into(),
                    size: 300_000,
                }],
            }),
            Call::GcodeRun(_)
            | Call::MachineHome(_)
            | Call::MachineEnable
            | Call::MachineDisable
            | Call::MachineRecover
            | Call::SessionReconnect => serde_json::to_value(&output),
            Call::JobStart(_) => serde_json::to_value(JobStartResult {
                file: "benchy.gcode".into(),
                total_bytes: Some(300_000),
                total_lines: Some(9000),
            }),
            Call::JobPause | Call::JobResume | Call::JobCancel => serde_json::to_value(Ack {}),
            Call::Estop => serde_json::to_value(EstopResult {
                halted: true,
                pending: false,
                dropped: 2,
            }),
            Call::ConfigReload => serde_json::to_value(ReloadResult {
                outcome: ReloadOutcome::Reloaded,
                errors: vec!["printers/trident.kdl:3:1: warning: example".into()],
                output: vec![
                    "session ended: every device halted, heaters off, motors released".into(),
                ],
                machine: Some("configured (motors released)".into()),
            }),
            Call::MachineAbort => serde_json::to_value(AbortResult {
                running: Some("gcode.run".into()),
                effect: AbortEffect::Signalled,
            }),
            Call::QueueClear => serde_json::to_value(QueueClearResult { dropped: 3 }),
            Call::LogGet(_) => serde_json::to_value(LogResult {
                events: vec![Event {
                    seq: 3,
                    t_s: 12.5,
                    level: Level::Info,
                    message: "state: connecting -> idle".into(),
                }],
                more: true,
                first_seq: 1,
            }),
            Call::FilesDelete(_) => serde_json::to_value(FilesDeleteResult {
                name: "benchy.gcode".into(),
            }),
        }
        .unwrap();
        requests.insert(
            c.method().into(),
            serde_json::to_value(c.request(i as u64 + 1)).unwrap(),
        );
        results.insert(c.method().into(), result);
    }
    assert_eq!(requests.len(), METHODS.len(), "a method is missing here");
    let note = |n: Notification| serde_json::to_value(ServerMessage::Notification(n)).unwrap();
    json!({
        "enums": enums(),
        "hello": ServerMessage::Hello(Hello {
            kind: "hello".into(),
            api: API_VERSION,
            daemon: "0.1.0".into(),
            printer: "trident".into(),
            instance: "5f1c0a9e3b7d2468".into(),
            methods: METHODS.iter().map(|(n, _)| (*n).to_string()).collect(),
        }),
        "requests": requests,
        "upload": UploadResult {
            name: "benchy.gcode".into(),
            size: 300_000,
            replaced: true,
        },
        "results": results,
        "response": ServerMessage::Response(Response {
            id: Some(7),
            result: Some(serde_json::to_value(&output).unwrap()),
            error: Some(error()),
        }),
        "notifications": {
            "state": note(Notification::State(Box::new(state()))),
            "event": note(Notification::Event(Event {
                seq: 3,
                t_s: 12.5,
                level: Level::Error,
                message: "machine faulted: emergency stop (api)".into(),
            })),
            "console": note(Notification::Console(ConsoleEntry {
                seq: 4,
                t_s: 13.5,
                client: 2,
                line: "M114".into(),
                output: vec!["X:1.000 Y:2.000 Z:3.000 E:0.000".into()],
                error: Some(error()),
            })),
            "job": note(Notification::Job(job_status())),
        },
    })
}

#[test]
fn web_fixture_matches_the_rust_types() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../web/src/lib/api/fixture.json");
    let want = serde_json::to_string_pretty(&fixture()).unwrap() + "\n";
    if std::env::var_os("KISEKI_UPDATE_FIXTURE").is_some() {
        std::fs::write(&path, &want).unwrap();
        return;
    }
    let have = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        have == want,
        "{} is out of date with kiseki-api: rerun with KISEKI_UPDATE_FIXTURE=1, then update web/src/lib/api/types.ts until `npm run check` passes",
        path.display()
    );
}

/// Every fixture message parses back as what it is.
#[test]
fn fixture_messages_parse() {
    let f = fixture();
    for (_, r) in f["requests"].as_object().unwrap() {
        parse_request(&r.to_string()).unwrap();
    }
    assert!(matches!(
        serde_json::from_value::<ServerMessage>(f["hello"].clone()).unwrap(),
        ServerMessage::Hello(_)
    ));
    for (_, n) in f["notifications"].as_object().unwrap() {
        assert!(matches!(
            serde_json::from_value::<ServerMessage>(n.clone()).unwrap(),
            ServerMessage::Notification(_)
        ));
    }
    serde_json::from_value::<StateDoc>(f["results"]["state.get"].clone()).unwrap();
}
