// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A nozzle resting on the bed of a printer that homes on its load cell:
//! the refusal carries `data.nozzle_on_bed` whatever homed (the API, a
//! line, a macro), also in another client's console, and the event of a
//! job that failed on it carries `nozzle_on_bed`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{
    ApiError, Call, ErrorCode, GcodeRunParams, HomeParams, JobStartParams, Notification, Summary,
    Topic, TopicsParams,
};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::{Daemon, DaemonOptions, LocalClient};
use std::path::Path;
use std::time::Duration;

fn run(c: &LocalClient, line: &str) -> Result<serde_json::Value, ApiError> {
    c.call_within(
        Call::GcodeRun(GcodeRunParams { line: line.into() }),
        Duration::from_secs(300),
    )
}

/// Off the bed, homed, then pressed 0.3 mm into it.
fn press(c: &LocalClient) {
    for l in ["FORCE_MOVE Z=2", "G28", "G1 Z0 F300", "FORCE_MOVE Z=-0.3"] {
        run(c, l).unwrap_or_else(|e| panic!("{l}: {e:?}"));
    }
}

#[test]
fn a_nozzle_on_the_bed_is_marked_in_answers_the_console_and_a_jobs_event() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::env::temp_dir().join(format!("kiseki-printer-on-bed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("top.kdl"),
        "format-version 1\ninclude \"sovol-sv06-ace-load-cell.kdl\"\n\
         gcode-macro \"HOME_IT\" { gcode \"G28 Z\"; }\n",
    )
    .unwrap();
    std::fs::write(dir.join("home.gcode"), "G28 Z\n").unwrap();
    let mut cfg = PrinterConfig::load(
        dir.join("top.kdl"),
        &LoadOptions {
            board_dirs: vec![root.join("configs/boards")],
            include_dirs: vec![root.join("configs/sim"), root.join("configs/printers")],
            ..Default::default()
        },
    )
    .unwrap();
    cfg.saved_data = dir.join("saved-data.kdl");
    let clock = kiseki_time::World::new(7);
    let (source, _sim) = kiseki_printer::sim_source(SimOptions {
        clock: Some(clock.clone()),
        seed: 7,
        start: Some([100.0, 100.0, 5.0]),
        ..SimOptions::default()
    });
    let daemon =
        Daemon::spawn(&clock, DaemonOptions::new("on-bed", Ok(cfg), source, &dir)).unwrap();
    let c = daemon.handle().client();
    c.wait_state(Duration::from_secs(30), |d| d.summary == Summary::Idle)
        .unwrap();
    let other = daemon.handle().client();
    other
        .call(Call::Subscribe(TopicsParams {
            topics: vec![Topic::Console, Topic::Event],
        }))
        .unwrap();
    c.call(Call::MachineEnable).unwrap();
    let marked = Some(serde_json::json!({ "nozzle_on_bed": true }));

    press(&c);
    let e = c
        .call_within(
            Call::MachineHome(HomeParams {
                axes: vec!["z".into()],
            }),
            Duration::from_secs(300),
        )
        .unwrap_err();
    assert_eq!((e.code, &e.data), (ErrorCode::Refused, &marked), "{e:?}");
    for l in ["G28 Z", "HOME_IT"] {
        press(&c);
        let e = run(&c, l).unwrap_err();
        assert_eq!((e.code, &e.data), (ErrorCode::Refused, &marked), "{e:?}");
    }
    // Another refusal is not marked.
    let e = run(&c, "BED_MESH_NONSENSE").unwrap_err();
    assert_eq!(e.data, None, "{e:?}");

    press(&c);
    c.call(Call::JobStart(JobStartParams {
        file: "home.gcode".into(),
        run: None,
    }))
    .unwrap();
    c.wait_state(Duration::from_secs(300), |d| {
        d.summary == Summary::Idle && d.last_job.is_some()
    })
    .unwrap();

    let (mut lines, mut events) = (Vec::new(), Vec::new());
    while let Some(n) = other.next_notification(Duration::from_secs(1)) {
        match n {
            Notification::Console(e) if e.error.as_ref().is_some_and(|e| e.data == marked) => {
                lines.push(e.line);
            }
            Notification::Event(e) if e.nozzle_on_bed => events.push(e.message),
            _ => {}
        }
    }
    assert_eq!(lines, ["G28 Z", "HOME_IT"]);
    assert_eq!(events.len(), 1, "{events:?}");
    assert!(events[0].starts_with("job home.gcode: "), "{events:?}");
    daemon.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}
