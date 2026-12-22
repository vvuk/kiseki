// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Setup guidance methods through the daemon API on the simulator in
//! virtual time: `setup.schema` for both formats and
//! `setup.board_resources`, in the config-error state (no printer
//! defined yet) and with a printer up.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::setup::SetupCall;
use kiseki_api::setup_schema::{
    BoardResources, BoardResourcesParams, Repeat, Schema, SchemaKind, SetupSchemaParams,
};
use kiseki_api::{Call, ErrorCode, Summary};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::setup::{Setup, SetupOptions};
use kiseki_printer::{Daemon, DaemonOptions, LocalClient};
use kiseki_time::Clock;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

static DIRS: AtomicU32 = AtomicU32::new(0);

struct Rig {
    clock: Clock,
    daemon: Option<Daemon>,
    dir: PathBuf,
}

impl Rig {
    fn new(seed: u64, cfg: Result<PrinterConfig, Vec<String>>) -> Rig {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-printer-setup-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let clock = kiseki_time::World::new(seed);
        let (source, _sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            ..SimOptions::default()
        });
        let mut opts = DaemonOptions::new("setup", cfg, source, &dir);
        opts.retry = None;
        opts.setup = Some(Arc::new(Setup::new(
            SetupOptions {
                deploy: None,
                config: dir.join("printer.kdl"),
                board_dirs: vec![root().join("configs/boards"), root().join("configs/sim")],
                include_dirs: vec![root().join("configs")],
                package: None,
                data: dir.join("data"),
                fw_tool: false,
                named: true,
            },
            Box::new(kiseki_machine::sim::with_model_calibration),
        )));
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        Rig {
            clock,
            daemon: Some(daemon),
            dir,
        }
    }

    fn client(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(d) = self.daemon.take() {
            if std::thread::panicking() {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| d.shutdown()));
            } else {
                d.shutdown();
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn schema(c: &LocalClient, kind: SchemaKind) -> Schema {
    serde_json::from_value(
        c.call(Call::Setup(SetupCall::Schema(SetupSchemaParams { kind })))
            .unwrap(),
    )
    .unwrap()
}

fn resources(c: &LocalClient, board: &str) -> Result<BoardResources, kiseki_api::ApiError> {
    c.call(Call::Setup(SetupCall::BoardResources(
        BoardResourcesParams {
            board: board.into(),
        },
    )))
    .map(|v| serde_json::from_value(v).unwrap())
}

fn check_answers(c: &LocalClient) {
    let p = schema(c, SchemaKind::Printer);
    assert_eq!(p.kind, SchemaKind::Printer);
    let names: Vec<&str> = p
        .nodes
        .iter()
        .filter(|n| n.parent.is_empty())
        .map(|n| n.name.as_str())
        .collect();
    assert!(names.contains(&"format-version"), "{names:?}");
    // Every child a node lists is a node whose parent is that node.
    for n in &p.nodes {
        let path = if n.parent.is_empty() {
            n.name.clone()
        } else {
            format!("{}/{}", n.parent, n.name)
        };
        for ch in &n.children {
            assert!(
                p.nodes.iter().any(|x| x.parent == path && &x.name == ch),
                "{path}/{ch}"
            );
        }
        assert!(!n.help.is_empty() && !n.example.is_empty(), "{path}");
    }
    let b = schema(c, SchemaKind::Board);
    assert_eq!(b.kind, SchemaKind::Board);
    assert!(b.nodes.iter().any(|n| n.name == "format-version"));
    assert!(
        p.nodes
            .iter()
            .all(|n| n.parent.is_empty() || n.repeat != Repeat::Keyed || !n.args.is_empty())
    );

    let r = resources(c, "btt-skr-mini-e3-v3.0").unwrap();
    assert_eq!(r.id, "btt-skr-mini-e3-v3.0");
    assert_eq!(r.mcu.chip, "STM32G0B1RE");
    assert_eq!(r.mcu.bootloader, "katapult");
    let steppers: Vec<&str> = r.steppers.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(steppers, ["X", "Y", "Z", "E"]);
    assert!(r.heaters.iter().any(|h| h.name == "HB"));
    assert!(r.pwm_outputs.iter().any(|h| h.name == "FAN0"));
    // A simulator board is found in the second directory.
    let sim = resources(c, "kiseki-sim-mainboard").unwrap();
    assert!(sim.simulated);
    let e = resources(c, "no-such-board").unwrap_err();
    assert_eq!(e.code, ErrorCode::NotFound);
    let e = resources(c, "../x").unwrap_err();
    assert_eq!(e.code, ErrorCode::BadRequest);
}

/// With no printer defined (the config does not load), both methods
/// answer: the guidance is what defines the first printer.
#[test]
fn answers_with_no_printer_defined() {
    let r = Rig::new(
        3,
        Err(vec![
            "printer.kdl: error: no printer is configured yet".into(),
        ]),
    );
    let c = r.client();
    r.clock.sleep(Duration::from_millis(100));
    let st: kiseki_api::StateDoc = serde_json::from_value(c.call(Call::StateGet).unwrap()).unwrap();
    assert_eq!(st.summary, Summary::ConfigError);
    check_answers(&c);
}

/// With a simulated printer up, the same answers.
#[test]
fn answers_with_a_printer_up() {
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards")],
                ..Default::default()
            },
        )
        .unwrap(),
    );
    let r = Rig::new(4, Ok(cfg));
    let c = r.client();
    r.clock.sleep(Duration::from_millis(2000));
    let st: kiseki_api::StateDoc = serde_json::from_value(c.call(Call::StateGet).unwrap()).unwrap();
    assert_eq!(st.summary, Summary::Idle);
    check_answers(&c);
}
