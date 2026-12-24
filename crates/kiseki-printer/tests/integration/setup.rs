// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The setup side of the daemon (`setup.*`, `crate::setup`): the config's
//! kind (`missing`, `empty`, `errors`, `ok`) with structured diagnostics,
//! the file API (read, validate, write with backups and conflicts, path
//! confinement, size limit, refusal while printing) and a printer defined
//! from nothing: written through the API, reloaded, its simulated devices
//! up. Virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use kiseki_api::setup::{
    BackupsParams, BackupsResult, ConfigKind, ConflictData, DeleteParams, EditParams, EditResult,
    FileKind, FilesResult, OutlineParams, ReadParams, ReadResult, SetupCall, SetupState,
    ValidateParams, ValidateResult, WriteParams, WriteResult,
};
use kiseki_api::{
    ApiError, Call, ErrorCode, JobStartParams, ReloadOutcome, ReloadResult, StateDoc, Summary,
};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::setup::{
    BACKUPS_KEPT, Gate, LOAD_MAX_BYTES, LOAD_MAX_FILES, NoGate, Setup, SetupOptions, TEMP_TRIES,
    hash, next_temp_names,
};
use kiseki_printer::{Daemon, DaemonOptions, LocalClient, SimSlot};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

static DIRS: AtomicU32 = AtomicU32::new(0);

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// A fresh directory for one test.
fn temp_dir(what: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "kiseki-setup-{what}-{}-{}",
        std::process::id(),
        DIRS.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The shipped printer config the tests define a printer with.
fn fixture() -> String {
    std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
        .unwrap()
}

/// A setup of `dir/printer.kdl` with the repository's boards and includes,
/// as `ks-printer serve --board-dir configs/boards --include-dir configs`.
fn setup_in(dir: &Path) -> Arc<Setup> {
    Arc::new(Setup::new(
        SetupOptions {
            deploy: None,
            config: dir.join("printer.kdl"),
            board_dirs: vec![root().join("configs/boards")],
            include_dirs: vec![root().join("configs")],
            package: None,
            data: dir.join("data"),
            fw_tool: false,
            named: true,
        },
        Box::new(kiseki_machine::sim::with_model_calibration),
    ))
}

struct Rig {
    daemon: Option<Daemon>,
    dir: PathBuf,
    sim: SimSlot,
    setup: Arc<Setup>,
}

impl Rig {
    /// A daemon on the simulator whose config file holds `text` (`None`:
    /// there is no file).
    fn new(seed: u64, text: Option<&str>) -> Rig {
        let dir = temp_dir("rig");
        if let Some(t) = text {
            std::fs::write(dir.join("printer.kdl"), t).unwrap();
        }
        let clock = kiseki_time::World::new(seed);
        let (source, sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        });
        let setup = setup_in(&dir);
        let lines = |e: kiseki_config::Error| -> Vec<String> {
            e.to_string().lines().map(String::from).collect()
        };
        let mut opts = DaemonOptions::new("printer", setup.load().map_err(lines), source, &dir);
        let s = setup.clone();
        opts.reload = Some(Box::new(move || s.load().map_err(lines)));
        opts.setup = Some(setup.clone());
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        Rig {
            daemon: Some(daemon),
            dir,
            sim,
            setup,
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

fn call<T: serde::de::DeserializeOwned>(c: &LocalClient, sc: SetupCall) -> Result<T, ApiError> {
    c.call(Call::Setup(sc))
        .map(|v| serde_json::from_value(v).unwrap())
}

fn wait(c: &LocalClient, secs: u64, pred: impl FnMut(&StateDoc) -> bool) -> StateDoc {
    match c.wait_state(Duration::from_secs(secs), pred) {
        Some(d) => d,
        None => panic!("state not reached within {secs} s: {:#?}", c.state()),
    }
}

fn write(id: &str, text: &str, base: Option<&str>) -> SetupCall {
    SetupCall::Write(WriteParams {
        id: id.into(),
        text: text.into(),
        base_hash: base.map(str::to_string),
        allow_errors: false,
    })
}

#[test]
fn with_no_config_file_the_daemon_reports_missing_and_drives_nothing() {
    let r = Rig::new(1, None);
    let c = r.client();
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::ConfigError);
    assert_eq!((d.config.ok, d.config.kind), (false, ConfigKind::Missing));
    assert_eq!(d.config.diagnostics.len(), 1, "{:?}", d.config.diagnostics);
    assert_eq!(d.config.diagnostics[0].file.as_deref(), Some("printer"));
    assert!(d.machine.is_none());
    let st: SetupState = call(&c, SetupCall::State).unwrap();
    assert_eq!(st.config.kind, ConfigKind::Missing);
    assert!(st.writable && st.why_not.is_none());
    assert_eq!(
        st.config.path,
        r.dir.join("printer.kdl").display().to_string()
    );
    assert!(st.user_board_dir.ends_with("boards"));
    let f: FilesResult = call(&c, SetupCall::Files).unwrap();
    let printer = f.files.iter().find(|f| f.id == "printer").unwrap();
    assert!(!printer.exists && printer.writable && printer.hash.is_none());
    assert!(
        f.files.iter().any(
            |f| f.kind == FileKind::Template && f.id == "template:ender3-skr-mini-test-fixture"
        )
    );
    assert!(f.files.iter().any(|f| f.id == "board:btt-skr-mini-e3-v3.0"
        && !f.writable
        && f.title.as_deref() == Some("BigTreeTech SKR Mini E3 V3.0")));
    assert!(
        r.sim.lock().unwrap().is_none(),
        "no simulated device opened"
    );
}

#[test]
fn an_empty_config_is_empty_and_a_broken_one_has_structured_errors() {
    let r = Rig::new(2, Some("// nothing yet\n"));
    let d = r.client().state().unwrap();
    assert_eq!(
        (d.summary, d.config.kind),
        (Summary::ConfigError, ConfigKind::Empty)
    );
    drop(r);

    let r = Rig::new(3, Some("format-version 1\nstepers {}\n"));
    let d = r.client().state().unwrap();
    assert_eq!(d.config.kind, ConfigKind::Errors);
    let e = &d.config.diagnostics[0];
    assert_eq!(e.file.as_deref(), Some("printer"));
    assert_eq!((e.line, e.col), (Some(2), Some(1)), "{e:?}");
    assert!(e.message.contains("stepers"), "{e:?}");
    assert!(!d.config.errors.is_empty(), "the text form stays beside it");
    assert!(r.sim.lock().unwrap().is_none());
}

/// The open point of the design: a printer defined from an empty file
/// through the API alone comes up on the simulator.
#[test]
fn a_printer_written_through_the_api_comes_up_on_the_simulator() {
    let r = Rig::new(4, Some(""));
    let c = r.client();
    assert_eq!(c.state().unwrap().config.kind, ConfigKind::Empty);
    let st: SetupState = call(&c, SetupCall::State).unwrap();
    assert!(!st.config.changed, "nothing saved since the load");
    let cur: ReadResult = call(
        &c,
        SetupCall::Read(ReadParams {
            id: "printer".into(),
            backup: None,
            from: None,
        }),
    )
    .unwrap();
    assert_eq!((cur.text.as_str(), cur.hash.clone()), ("", hash(b"")));
    let text = fixture();
    // The draft validated first: the loader's own check, nothing driven.
    let v: ValidateResult = call(
        &c,
        SetupCall::Validate(ValidateParams {
            target: "printer".into(),
            drafts: [("printer".to_string(), text.clone())].into(),
        }),
    )
    .unwrap();
    assert!(v.loads, "{:?}", v.diagnostics);
    let s = v.summary.unwrap();
    assert_eq!(s.devices[0].name, "main");
    assert_eq!(s.devices[0].board, "btt-skr-mini-e3-v3.0");
    assert!(
        s.devices[0].options.iter().any(|o| o.key == "link"),
        "{:?}",
        s.devices[0]
    );
    assert_eq!(s.axes, ["x", "y", "z"]);
    assert!(r.sim.lock().unwrap().is_none());

    let w: WriteResult = call(&c, write("printer", &text, Some(&cur.hash))).unwrap();
    assert_eq!(w.hash, hash(text.as_bytes()));
    assert!(w.backup.is_some(), "the empty file was backed up");
    assert_eq!(
        std::fs::read_to_string(r.dir.join("printer.kdl")).unwrap(),
        text
    );
    // Saved, not applied: the state is still the last load's, and says
    // the file changed since.
    let st: SetupState = call(&c, SetupCall::State).unwrap();
    assert_eq!(
        (st.config.kind, st.config.changed),
        (ConfigKind::Empty, true)
    );

    let x: ReloadResult = serde_json::from_value(c.call(Call::ConfigReload).unwrap()).unwrap();
    assert_eq!(x.outcome, ReloadOutcome::Reloaded, "{x:?}");
    let d = wait(&c, 30, |d| {
        d.summary == Summary::Idle && d.machine.is_some()
    });
    assert_eq!((d.config.ok, d.config.kind), (true, ConfigKind::Ok));
    assert_eq!(d.machine.unwrap().devices.len(), 1);
    assert!(
        r.sim.lock().unwrap().is_some(),
        "the simulated devices are up"
    );
    let st: SetupState = call(&c, SetupCall::State).unwrap();
    assert_eq!(
        (st.config.kind, st.summary, st.config.changed),
        (ConfigKind::Ok, Summary::Idle, false)
    );
}

#[test]
fn a_broken_write_needs_allow_errors_and_a_failed_apply_reports_diagnostics() {
    let r = Rig::new(5, Some(""));
    let c = r.client();
    let broken = "format-version 1\nstepers {}\n";
    let e = call::<WriteResult>(&c, write("printer", broken, Some(&hash(b"")))).unwrap_err();
    assert_eq!(e.code, ErrorCode::BadRequest, "{e}");
    let diags = &e.data.as_ref().unwrap()["diagnostics"];
    assert_eq!(diags[0]["line"], 2);
    assert_eq!(
        std::fs::read_to_string(r.dir.join("printer.kdl")).unwrap(),
        ""
    );
    let mut p = WriteParams {
        id: "printer".into(),
        text: broken.into(),
        base_hash: Some(hash(b"")),
        allow_errors: true,
    };
    let w: WriteResult = call(&c, SetupCall::Write(p.clone())).unwrap();
    assert_eq!(w.diagnostics[0].line, Some(2));
    let x: ReloadResult = serde_json::from_value(c.call(Call::ConfigReload).unwrap()).unwrap();
    assert_eq!(x.outcome, ReloadOutcome::Invalid);
    assert_eq!(x.diagnostics[0].line, Some(2));
    assert_eq!(c.state().unwrap().config.kind, ConfigKind::Errors);
    // A stale base: conflict, with the file as it is.
    p.text = fixture();
    let e = call::<WriteResult>(&c, SetupCall::Write(p)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Conflict);
    let now: ConflictData = serde_json::from_value(e.data.unwrap()).unwrap();
    assert_eq!(
        (now.text.as_str(), now.hash),
        (broken, Some(hash(broken.as_bytes())))
    );
}

#[test]
fn writes_are_refused_while_printing() {
    let r = Rig::new(6, Some(&fixture()));
    let c = r.client();
    wait(&c, 30, |d| d.summary == Summary::Idle);
    std::fs::write(r.dir.join("dwell.gcode"), "G4 P600000\n").unwrap();
    c.call(Call::JobStart(JobStartParams {
        file: "dwell.gcode".into(),
        run: None,
    }))
    .unwrap();
    wait(&c, 30, |d| d.summary == Summary::Printing);
    let cur = hash(fixture().as_bytes());
    let e = call::<WriteResult>(&c, write("printer", &fixture(), Some(&cur))).unwrap_err();
    assert_eq!(
        (e.code, e.summary),
        (ErrorCode::State, Some(Summary::Printing)),
        "{e}"
    );
    let e = call::<Value>(
        &c,
        SetupCall::Delete(DeleteParams {
            id: "include:x.kdl".into(),
            base_hash: cur.clone(),
        }),
    )
    .unwrap_err();
    assert_eq!(e.code, ErrorCode::State);
    let st: SetupState = call(&c, SetupCall::State).unwrap();
    assert!(!st.writable && st.why_not.is_some());
    // Reading and checking stay open.
    let v: ValidateResult = call(
        &c,
        SetupCall::Validate(ValidateParams {
            target: "printer".into(),
            drafts: Default::default(),
        }),
    )
    .unwrap();
    assert!(v.loads);
    c.call(Call::JobCancel).unwrap();
}

#[test]
fn outline_and_edit_over_the_api() {
    let r = Rig::new(7, None);
    let c = r.client();
    let v = c
        .call(Call::Setup(SetupCall::Outline(OutlineParams {
            text: "device \"main\" board=\"b\" {\n    link \"usb\"\n}\n".into(),
            kind: FileKind::Printer,
        })))
        .unwrap();
    assert_eq!(v["nodes"][0]["name"], "device");
    assert_eq!(v["nodes"][0]["props"][0]["key"], "board");
    assert_eq!(v["nodes"][0]["children"][0]["args"][0]["value"], "usb");
    let v = c
        .call(Call::Setup(SetupCall::Outline(OutlineParams {
            text: "device {".into(),
            kind: FileKind::Printer,
        })))
        .unwrap();
    assert!(v["parse_error"]["message"].is_string(), "{v}");
    let p: EditParams = serde_json::from_value(serde_json::json!({
        "text": "device \"main\" board=\"b\" // the board\n",
        "edits": [{"op": "set-prop", "node": [0], "key": "board", "value": "c"},
                  {"op": "add-node", "parent": [0], "index": null, "text": "link \"usb\""}]
    }))
    .unwrap();
    let e: EditResult = call(&c, SetupCall::Edit(p)).unwrap();
    assert_eq!(
        e.text,
        "device \"main\" board=\"c\" {\n    link \"usb\"\n} // the board\n"
    );
    let p: EditParams = serde_json::from_value(serde_json::json!({
        "text": "a 1\n", "edits": [{"op": "remove-node", "node": [3]}]
    }))
    .unwrap();
    assert_eq!(
        call::<EditResult>(&c, SetupCall::Edit(p)).unwrap_err().code,
        ErrorCode::BadRequest
    );
}

// ------------------------------------------------------------------ the file API alone

#[test]
fn writes_back_up_conflict_and_keep_the_newest_backups() {
    let dir = temp_dir("files");
    let s = setup_in(&dir);
    let w = |text: &str, base: Option<&str>| {
        s.write(
            &WriteParams {
                id: "include:parts/extra.kdl".into(),
                text: text.into(),
                base_hash: base.map(str::to_string),
                allow_errors: true,
            },
            Summary::ConfigError,
            &NoGate,
        )
    };
    // New: base null; the directory is made.
    let a = w("// a\n", None).unwrap();
    assert_eq!(a.backup, None);
    assert_eq!(
        std::fs::read_to_string(dir.join("parts/extra.kdl")).unwrap(),
        "// a\n"
    );
    // Null base on a file that exists, a stale base: conflict.
    assert_eq!(w("// b\n", None).unwrap_err().code, ErrorCode::Conflict);
    assert_eq!(
        w("// b\n", Some(&hash(b"x"))).unwrap_err().code,
        ErrorCode::Conflict
    );
    let mut base = a.hash;
    for i in 0..BACKUPS_KEPT + 2 {
        let r = w(&format!("// {i}\n"), Some(&base)).unwrap();
        assert!(r.backup.is_some());
        base = r.hash;
    }
    let b: BackupsResult = serde_json::from_value(
        s.handle(
            &SetupCall::Backups(BackupsParams {
                id: "include:parts/extra.kdl".into(),
            }),
            Summary::Idle,
            &NoGate,
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(b.backups.len(), BACKUPS_KEPT);
    assert!(b.backups[0].name > b.backups[1].name, "newest first");
    assert!(b.backups[0].time.ends_with('Z'), "{:?}", b.backups[0]);
    let newest = s
        .read(&ReadParams {
            id: "include:parts/extra.kdl".into(),
            backup: Some(b.backups[0].name.clone()),
            from: None,
        })
        .unwrap();
    assert_eq!(newest.text, format!("// {}\n", BACKUPS_KEPT));
    // No temporary file left beside it.
    let names: Vec<String> = std::fs::read_dir(dir.join("parts"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, ["extra.kdl"]);
    // Deleted with the hash it has; backed up first.
    let gone = s.delete(
        &DeleteParams {
            id: "include:parts/extra.kdl".into(),
            base_hash: base.clone(),
        },
        Summary::Idle,
        &NoGate,
    );
    assert!(gone.is_ok(), "{gone:?}");
    assert!(!dir.join("parts/extra.kdl").exists());
    assert_eq!(
        s.delete(
            &DeleteParams {
                id: "printer".into(),
                base_hash: base
            },
            Summary::Idle,
            &NoGate,
        )
        .unwrap_err()
        .code,
        ErrorCode::Refused
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn file_ids_stay_inside_their_directories() {
    let dir = temp_dir("confine");
    let outside = temp_dir("outside");
    std::fs::write(outside.join("secret.kdl"), "x 1\n").unwrap();
    let s = setup_in(&dir);
    let read = |id: &str| {
        s.read(&ReadParams {
            id: id.into(),
            backup: None,
            from: None,
        })
        .map(|r| r.text)
    };
    for id in [
        "include:../outside/secret.kdl",
        "include:/etc/passwd",
        "include:a/../../x.kdl",
        "include:tokens",
        "board:../x",
        "board:a/b",
        "template:../printers/x",
        "nonsense",
    ] {
        let e = read(id).unwrap_err();
        assert!(
            matches!(e.code, ErrorCode::Refused | ErrorCode::BadRequest),
            "{id}: {e}"
        );
    }
    // A link out of the config's directory is refused, for reading and
    // writing.
    std::os::unix::fs::symlink(outside.join("secret.kdl"), dir.join("link.kdl")).unwrap();
    assert_eq!(
        read("include:link.kdl").unwrap_err().code,
        ErrorCode::Refused
    );
    std::os::unix::fs::symlink(&outside, dir.join("boards")).unwrap();
    let e = s
        .write(
            &WriteParams {
                id: "board:new".into(),
                text: "x".into(),
                base_hash: None,
                allow_errors: true,
            },
            Summary::Idle,
            &NoGate,
        )
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e}");
    // A backup name is a name, not a path.
    let e = s
        .read(&ReadParams {
            id: "printer".into(),
            backup: Some("../../printer.kdl".into()),
            from: None,
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::BadRequest);
    // Read-only: a template, a shipped board.
    for id in [
        "template:ender3-skr-mini-test-fixture",
        "board:btt-skr-mini-e3-v3.0",
    ] {
        assert!(read(id).is_ok(), "{id}");
        let e = s
            .write(
                &WriteParams {
                    id: id.into(),
                    text: "x".into(),
                    base_hash: None,
                    allow_errors: true,
                },
                Summary::Idle,
                &NoGate,
            )
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Refused, "{id}: {e}");
    }
    assert_eq!(
        read("include:missing.kdl").unwrap_err().code,
        ErrorCode::NotFound
    );
    // Over the size limit.
    let big = "// x\n".repeat(kiseki_api::setup::MAX_FILE / 4);
    let e = s
        .write(
            &WriteParams {
                id: "printer".into(),
                text: big,
                base_hash: None,
                allow_errors: true,
            },
            Summary::Idle,
            &NoGate,
        )
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::TooLarge);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&outside);
}

/// Validation with drafts is the loader's: a draft of every shipped
/// printer config gives what the file on disk gives, and a new board that
/// exists only as a draft is found by the printer draft that names it.
#[test]
fn drafts_validate_as_the_files_would() {
    for sub in ["configs/printers", "configs/sim", "configs/machines"] {
        for e in std::fs::read_dir(root().join(sub)).unwrap() {
            let p = e.unwrap().path();
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            if !name.ends_with(".kdl")
                || name.ends_with(".board.kdl")
                || name.contains("saved-data")
            {
                continue;
            }
            let s = Setup::new(
                SetupOptions {
                    deploy: None,
                    config: p.clone(),
                    board_dirs: vec![root().join("configs/boards"), root().join("configs/sim")],
                    include_dirs: vec![root().join("configs")],
                    package: None,
                    data: std::env::temp_dir(),
                    fw_tool: false,
                    named: true,
                },
                Box::new(|c| c),
            );
            let disk = s
                .validate(&ValidateParams {
                    target: "printer".into(),
                    drafts: Default::default(),
                })
                .unwrap();
            let draft = s
                .validate(&ValidateParams {
                    target: "printer".into(),
                    drafts: [("printer".to_string(), std::fs::read_to_string(&p).unwrap())].into(),
                })
                .unwrap();
            assert_eq!(disk, draft, "{name}");
            // A broken draft: the problem at its line, in `printer`.
            let broken = format!("{}\nstepers {{}}\n", std::fs::read_to_string(&p).unwrap());
            let lines = broken.lines().count() as u32;
            let b = s
                .validate(&ValidateParams {
                    target: "printer".into(),
                    drafts: [("printer".to_string(), broken)].into(),
                })
                .unwrap();
            assert!(!b.loads, "{name}");
            assert!(
                b.diagnostics
                    .iter()
                    .any(|d| d.file.as_deref() == Some("printer") && d.line == Some(lines)),
                "{name}: {:?}",
                b.diagnostics
            );
        }
    }

    // A board that is only a draft, a copy of a shipped one.
    let dir = temp_dir("drafts");
    let s = setup_in(&dir);
    let printer = fixture().replace("btt-skr-mini-e3-v3.0", "my-board");
    let shipped =
        std::fs::read_to_string(root().join("configs/boards/btt-skr-mini-e3-v3.0.board.kdl"))
            .unwrap();
    let board = shipped.as_str();
    let v = s
        .validate(&ValidateParams {
            target: "printer".into(),
            drafts: [
                ("printer".to_string(), printer.clone()),
                ("board:my-board".to_string(), board.to_string()),
            ]
            .into(),
        })
        .unwrap();
    assert!(v.loads, "{:?}", v.diagnostics);
    assert_eq!(v.summary.unwrap().devices[0].board, "my-board");
    // The board alone, and broken.
    let v = s
        .validate(&ValidateParams {
            target: "board:my-board".into(),
            drafts: [("board:my-board".to_string(), board.to_string())].into(),
        })
        .unwrap();
    assert!(v.loads, "{:?}", v.diagnostics);
    let v = s
        .validate(&ValidateParams {
            target: "board:my-board".into(),
            drafts: [(
                "board:my-board".to_string(),
                format!("{board}stepper \"Q\"\n"),
            )]
            .into(),
        })
        .unwrap();
    assert!(!v.loads);
    assert!(
        v.diagnostics
            .iter()
            .all(|d| d.file.as_deref() == Some("board:my-board")),
        "{:?}",
        v.diagnostics
    );
    // Without the board draft the printer draft names an unknown board.
    let v = s
        .validate(&ValidateParams {
            target: "printer".into(),
            drafts: [("printer".to_string(), printer)].into(),
        })
        .unwrap();
    assert!(!v.loads);
    assert!(!dir.join("boards").exists(), "validation writes nothing");
    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------------------------------ review fixes

fn wp(id: &str, text: &str, base: Option<String>) -> WriteParams {
    WriteParams {
        id: id.into(),
        text: text.into(),
        base_hash: base,
        allow_errors: true,
    }
}

/// Run `f` on a thread with the 2 MiB stack of the daemon's threads.
#[allow(clippy::disallowed_methods)] // a plain thread, no virtual time
fn small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap()
}

/// Client text nested deep (`setup.edit`'s new node, `setup.outline`,
/// `setup.validate`) and a deep board file on disk give errors, not a
/// stack overflow (an abort of the daemon).
#[test]
fn deep_text_from_a_client_or_a_file_is_an_error_not_an_abort() {
    let dir = temp_dir("deep");
    let s = setup_in(&dir);
    let deep = format!("{}{}", "a{".repeat(5000), "}".repeat(5000));
    let chain = format!("a {}b", "/-".repeat(5000));
    for bad in [deep.clone(), chain] {
        let (s1, b) = (s.clone(), bad.clone());
        let r = small_stack(move || {
            let p: EditParams = serde_json::from_value(serde_json::json!({
                "text": "x 1\n",
                "edits": [{"op": "add-node", "parent": [], "index": null, "text": b}]
            }))
            .unwrap();
            s1.handle(&SetupCall::Edit(p), Summary::Idle, &NoGate)
        });
        assert_eq!(r.unwrap_err().code, ErrorCode::BadRequest);
        let (s1, b) = (s.clone(), bad.clone());
        let r = small_stack(move || {
            s1.handle(
                &SetupCall::Outline(OutlineParams {
                    text: b,
                    kind: FileKind::Printer,
                }),
                Summary::Idle,
                &NoGate,
            )
        });
        assert!(r.unwrap()["parse_error"]["message"].is_string());
        let (s1, b) = (s.clone(), bad.clone());
        let r = small_stack(move || {
            s1.validate(&ValidateParams {
                target: "printer".into(),
                drafts: [("printer".to_string(), b)].into(),
            })
        });
        assert!(!r.unwrap().loads);
    }
    // A deep board in the user board directory: listed, without a title.
    std::fs::create_dir_all(dir.join("boards")).unwrap();
    std::fs::write(
        dir.join("boards/deep.board.kdl"),
        format!("board {{ name \"x\" }}\n{deep}"),
    )
    .unwrap();
    let s1 = s.clone();
    let f = small_stack(move || s1.files());
    let b = f.files.iter().find(|f| f.id == "board:deep").unwrap();
    assert!(b.exists && b.title.is_none(), "{b:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// An include id never names the printer config, a user board or a file
/// in the data directory (finding: `include:printer.kdl` deleted the
/// config; backups could be forged).
#[test]
fn include_ids_do_not_alias_the_config_boards_or_data() {
    let dir = temp_dir("alias");
    std::fs::write(dir.join("printer.kdl"), "// precious\n").unwrap();
    std::fs::create_dir_all(dir.join("boards")).unwrap();
    std::fs::write(dir.join("boards/mine.board.kdl"), "board { name \"m\" }\n").unwrap();
    let s = setup_in(&dir);
    std::fs::create_dir_all(dir.join("data/config-backups/printer")).unwrap();
    for id in [
        "include:printer.kdl",
        "include:./printer.kdl",
        "include:boards/mine.board.kdl",
        "include:boards/new.kdl",
        "include:data/config-backups/printer/20990101T000000.000Z-000.kdl",
        "include:data/x.kdl",
    ] {
        let e = s
            .read(&ReadParams {
                id: id.into(),
                backup: None,
                from: None,
            })
            .unwrap_err();
        assert!(
            matches!(e.code, ErrorCode::Refused | ErrorCode::BadRequest),
            "{id}: {e}"
        );
        let e = s
            .write(&wp(id, "x 1\n", None), Summary::Idle, &NoGate)
            .unwrap_err();
        assert!(
            matches!(e.code, ErrorCode::Refused | ErrorCode::BadRequest),
            "{id}: {e}"
        );
    }
    let e = s
        .delete(
            &DeleteParams {
                id: "include:printer.kdl".into(),
                base_hash: hash(b"// precious\n"),
            },
            Summary::Idle,
            &NoGate,
        )
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e}");
    assert_eq!(
        std::fs::read_to_string(dir.join("printer.kdl")).unwrap(),
        "// precious\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A config kept in a shipped directory is not written (the tracked or
/// packaged files would be overwritten).
#[test]
fn files_in_shipped_directories_are_read_only() {
    let s = Setup::new(
        SetupOptions {
            deploy: None,
            config: root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            board_dirs: vec![root().join("configs/boards")],
            include_dirs: vec![root().join("configs")],
            package: None,
            data: temp_dir("shipped-data"),
            fw_tool: false,
            named: true,
        },
        Box::new(|c| c),
    );
    let f = s.files();
    for id in ["printer", "include:sovol-zero.kdl"] {
        if let Some(x) = f.files.iter().find(|x| x.id == id) {
            assert!(!x.writable, "{id}");
        }
    }
    let e = s
        .write(&wp("printer", "x 1\n", None), Summary::Idle, &NoGate)
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e}");
    assert!(e.message.contains("shipped"), "{e}");
    assert!(e.message.contains("--include-dir"), "{e}");
}

/// A daemon in a deploy tree: a config elsewhere gets its include and board
/// from the tree with no option, and that include is not written; a config
/// kept in the tree's own `configs/printers/` is.
#[test]
fn a_deploy_tree_is_searched_and_its_printer_config_is_writable() {
    let home = temp_dir("deploy");
    let printers = home.join("tree/configs/printers");
    let boards = home.join("tree/configs/boards");
    std::fs::create_dir_all(&printers).unwrap();
    std::fs::create_dir_all(&boards).unwrap();
    std::fs::write(printers.join("p.kdl"), fixture()).unwrap();
    for e in std::fs::read_dir(root().join("configs/boards")).unwrap() {
        let e = e.unwrap();
        std::fs::copy(e.path(), boards.join(e.file_name())).unwrap();
    }
    let user = "format-version 1\ninclude \"printers/p.kdl\"\n";
    std::fs::create_dir_all(home.join("user")).unwrap();
    std::fs::write(home.join("user/printer.kdl"), user).unwrap();
    let setup = |config: PathBuf| {
        Setup::new(
            SetupOptions {
                config,
                deploy: Some(home.join("tree")),
                data: home.join("data"),
                named: true,
                ..SetupOptions::default()
            },
            Box::new(|c| c),
        )
    };
    let s = setup(home.join("user/printer.kdl"));
    let c = s.load().map_err(|e| e.to_string()).unwrap();
    assert!(c.devices[0].board_file.starts_with(&boards));
    let e = s
        .write(
            &wp(
                "include:printers/p.kdl",
                "// y\n",
                Some(hash(fixture().as_bytes())),
            ),
            Summary::Idle,
            &NoGate,
        )
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e}");
    let w = setup(printers.join("p.kdl"))
        .write(
            &wp("printer", "// mine\n", Some(hash(fixture().as_bytes()))),
            Summary::Idle,
            &NoGate,
        )
        .unwrap();
    assert!(w.info.writable);
    let _ = std::fs::remove_dir_all(&home);
}

/// A search directory that contains the config's directory (`--include-dir
/// ~`), or lies inside it (`--include-dir ~/printer/common`), leaves the
/// user's config and includes writable; only `printers/` below a containing
/// include directory holds shipped files.
#[test]
fn search_directories_around_the_config_leave_its_files_writable() {
    let home = temp_dir("around");
    let dir = home.join("printer");
    let common = dir.join("common");
    std::fs::create_dir_all(&common).unwrap();
    std::fs::write(dir.join("printer.kdl"), "// mine\n").unwrap();
    std::fs::write(dir.join("inc.kdl"), "// inc\n").unwrap();
    std::fs::write(common.join("c.kdl"), "// c\n").unwrap();
    let setup = |config: PathBuf| {
        Setup::new(
            SetupOptions {
                deploy: None,
                config,
                board_dirs: vec![home.clone()],
                include_dirs: vec![home.clone(), common.clone()],
                package: None,
                data: home.join("data"),
                fw_tool: false,
                named: true,
            },
            Box::new(|c| c),
        )
    };
    let s = setup(dir.join("printer.kdl"));
    for (id, file, text) in [
        ("printer", dir.join("printer.kdl"), "// mine\n"),
        ("include:inc.kdl", dir.join("inc.kdl"), "// inc\n"),
        ("include:common/c.kdl", common.join("c.kdl"), "// c\n"),
        // Found in the include directory inside the config's directory.
        (
            "include:c.kdl",
            common.join("c.kdl"),
            "// include:common/c.kdl\n",
        ),
    ] {
        let next = format!("// {id}\n");
        s.write(
            &wp(id, &next, Some(hash(text.as_bytes()))),
            Summary::Idle,
            &NoGate,
        )
        .unwrap_or_else(|e| panic!("{id}: {e}"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), next, "{id}");
    }
    let b = s
        .write(&wp("board:mine", "// b\n", None), Summary::Idle, &NoGate)
        .unwrap();
    assert!(b.info.writable);
    // A config kept in `printers/` of a containing include directory is
    // what Kiseki ships there: read-only, and the message names the option.
    let shipped = home.join("printers");
    std::fs::create_dir_all(&shipped).unwrap();
    std::fs::write(shipped.join("x.kdl"), "// x\n").unwrap();
    let e = setup(shipped.join("x.kdl"))
        .write(
            &wp("printer", "// y\n", Some(hash(b"// x\n"))),
            Summary::Idle,
            &NoGate,
        )
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e}");
    assert!(
        e.message
            .contains(&format!("--include-dir {}", home.display())),
        "{e}"
    );
    let _ = std::fs::remove_dir_all(&home);
}

/// A write keeps the file's mode; a new file and every backup are 0600;
/// the temporary file is never a link planted beside the file.
#[test]
fn writes_keep_the_mode_and_do_not_follow_a_planted_link() {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let dir = temp_dir("modes");
    let s = setup_in(&dir);
    let p = dir.join("printer.kdl");
    std::fs::write(&p, "// v1\nmachine { password \"s3cret\" }\n").unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
    let victim = dir.join("victim.txt");
    std::fs::write(&victim, "keep").unwrap();
    // Links at the next temporary names (the backup takes the first, the
    // file's write tries the others): each is skipped, never followed
    // (`O_EXCL`), and the write takes the next free name.
    let planted = next_temp_names(&p, 4);
    for l in &planted {
        std::os::unix::fs::symlink(&victim, l).unwrap();
    }
    let base = hash(&std::fs::read(&p).unwrap());
    let w = s
        .write(
            &wp("printer", "// v2\n", Some(base)),
            Summary::Idle,
            &NoGate,
        )
        .unwrap();
    assert_eq!(mode(&p), 0o600);
    assert!(
        !std::fs::symlink_metadata(&p)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "// v2\n");
    for l in &planted {
        assert!(
            std::fs::symlink_metadata(l)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }
    let b = dir
        .join("data/config-backups/printer")
        .join(w.backup.unwrap());
    assert_eq!(mode(&b), 0o600);
    // A wider mode is kept as it was; a new file is 0600.
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o640)).unwrap();
    s.write(
        &wp("printer", "// v3\n", Some(hash(b"// v2\n"))),
        Summary::Idle,
        &NoGate,
    )
    .unwrap();
    assert_eq!(mode(&p), 0o640);
    s.write(
        &wp("include:new.kdl", "// n\n", None),
        Summary::Idle,
        &NoGate,
    )
    .unwrap();
    assert_eq!(mode(&dir.join("new.kdl")), 0o600);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every name the write would try taken by a planted link: the write
/// fails, nothing is followed and the file stays as it was.
#[test]
fn a_write_with_every_temporary_name_taken_fails_and_follows_nothing() {
    let dir = temp_dir("taken");
    let s = setup_in(&dir);
    let p = dir.join("printer.kdl");
    std::fs::write(&p, "// v1\n").unwrap();
    let victim = dir.join("victim.txt");
    std::fs::write(&victim, "keep").unwrap();
    // The backup's own temporary file comes first: its name is free.
    let planted = next_temp_names(&p, TEMP_TRIES + 1);
    for l in &planted[1..] {
        std::os::unix::fs::symlink(&victim, l).unwrap();
    }
    let e = s
        .write(
            &wp("printer", "// v2\n", Some(hash(b"// v1\n"))),
            Summary::Idle,
            &NoGate,
        )
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Io, "{e}");
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "// v1\n");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Backups later by name than now (a clock behind, a board without a
/// real-time clock): the backup just made is kept and named in the reply.
#[test]
fn rotation_never_removes_the_backup_just_made() {
    let dir = temp_dir("rotate");
    let s = setup_in(&dir);
    let p = dir.join("printer.kdl");
    std::fs::write(&p, "// precious v1\n").unwrap();
    let bd = dir.join("data/config-backups/printer");
    std::fs::create_dir_all(&bd).unwrap();
    for i in 0..BACKUPS_KEPT {
        std::fs::write(bd.join(format!("20990101T0000{i:02}.000Z-000.kdl")), "old").unwrap();
    }
    std::fs::write(bd.join("00000050-20990101T000000.000Z.kdl"), "numbered").unwrap();
    let w = s
        .write(
            &wp("printer", "// v2\n", Some(hash(b"// precious v1\n"))),
            Summary::Idle,
            &NoGate,
        )
        .unwrap();
    let name = w.backup.unwrap();
    assert!(name.starts_with("00000051-"), "{name}");
    assert_eq!(
        std::fs::read_to_string(bd.join(&name)).unwrap(),
        "// precious v1\n"
    );
    let b: BackupsResult = serde_json::from_value(
        s.handle(
            &SetupCall::Backups(BackupsParams {
                id: "printer".into(),
            }),
            Summary::Idle,
            &NoGate,
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(b.backups.len(), BACKUPS_KEPT);
    assert_eq!(b.backups[0].name, name, "newest first");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A reload of a file that does not load: `setup.state` describes the
/// config that runs, as `state.get` does, says the disk differs, and
/// lists the disk's errors on their own.
#[test]
fn after_a_failed_reload_setup_state_agrees_with_state_get() {
    let r = Rig::new(9, Some(&fixture()));
    let c = r.client();
    wait(&c, 30, |d| d.summary == Summary::Idle);
    let bad = format!("{}\nfrobnicate 1\n", fixture());
    let w = SetupCall::Write(wp("printer", &bad, Some(hash(fixture().as_bytes()))));
    call::<WriteResult>(&c, w).unwrap();
    let x: ReloadResult = serde_json::from_value(c.call(Call::ConfigReload).unwrap()).unwrap();
    assert_eq!(x.outcome, ReloadOutcome::Invalid);
    assert!(!x.diagnostics.is_empty(), "{x:?}");
    let st: SetupState = call(&c, SetupCall::State).unwrap();
    let d = c.state().unwrap();
    assert_eq!((d.config.kind, d.config.ok), (ConfigKind::Ok, true));
    assert_eq!(st.config.kind, ConfigKind::Ok);
    assert!(st.config.changed, "the disk differs from what runs");
    assert!(
        st.config
            .load_errors
            .iter()
            .any(|e| e.message.contains("frobnicate")),
        "{:?}",
        st.config.load_errors
    );
}

/// `setup.validate` reads a bounded amount: a file included many times is
/// refused at its second include (the review's 3000-fold fan-out held the
/// files thread, and under `--sim` tripped the watchdog), and a load
/// stops at [`LOAD_MAX_FILES`] files and [`LOAD_MAX_BYTES`] bytes.
#[test]
#[allow(clippy::disallowed_methods)] // a bound on real time: no virtual clock here
fn validate_is_bounded() {
    let dir = temp_dir("bound");
    let s = setup_in(&dir);
    let check = |draft: String| {
        let t = std::time::Instant::now();
        let v = s
            .validate(&ValidateParams {
                target: "printer".into(),
                drafts: [("printer".to_string(), draft)].into(),
            })
            .unwrap();
        assert!(!v.loads);
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        format!("{:?}", v.diagnostics)
    };
    let fan = format!(
        "format-version 1\n{}",
        "include \"printers/ender3-skr-mini-eddy.kdl\"\n".repeat(3000)
    );
    let d = check(fan);
    assert!(d.contains("included a second time"), "{d}");
    // Many different files.
    std::fs::create_dir_all(dir.join("i")).unwrap();
    let mut many = String::from("format-version 1\n");
    for i in 0..LOAD_MAX_FILES + 2 {
        std::fs::write(dir.join(format!("i/{i}.kdl")), "format-version 1\n").unwrap();
        many.push_str(&format!("include \"i/{i}.kdl\"\n"));
    }
    let d = check(many);
    assert!(d.contains("files read in one load"), "{d}");
    // Too many bytes.
    let big = "// x\n".repeat((LOAD_MAX_BYTES / 5 + 1) as usize);
    std::fs::write(dir.join("big.kdl"), big).unwrap();
    let d = check("format-version 1\ninclude \"big.kdl\"\n".into());
    assert!(d.contains("read in one load"), "{d}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `text` with `include "<path>"` after its `format-version`.
fn with_include(text: &str, path: &str) -> String {
    text.replacen(
        "format-version 1\n",
        &format!("format-version 1\ninclude \"{path}\"\n"),
        1,
    )
}

/// A draft's include reads only the config's directory, the include
/// directories and what the saved config reads already.
#[test]
fn a_drafts_include_stays_in_the_allowed_places() {
    let base = temp_dir("places");
    let dir = base.join("cfg");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(base.join("outside")).unwrap();
    std::fs::write(base.join("outside/s.kdl"), "secret-node 1\n").unwrap();
    std::fs::write(base.join("shared.kdl"), "format-version 1\n").unwrap();
    // The saved config includes ../shared.kdl: a draft may too.
    std::fs::write(
        dir.join("printer.kdl"),
        with_include(&fixture(), "../shared.kdl"),
    )
    .unwrap();
    let s = setup_in(&dir);
    let v = s
        .validate(&ValidateParams {
            target: "printer".into(),
            drafts: [(
                "printer".to_string(),
                with_include(&fixture(), "../shared.kdl"),
            )]
            .into(),
        })
        .unwrap();
    assert!(v.loads, "{:?}", v.diagnostics);
    let v = s
        .validate(&ValidateParams {
            target: "printer".into(),
            drafts: [(
                "printer".to_string(),
                "format-version 1\ninclude \"../outside/s.kdl\"\n".to_string(),
            )]
            .into(),
        })
        .unwrap();
    assert!(!v.loads);
    let all = format!("{:?}", v.diagnostics);
    assert!(all.contains("outside the config's directory"), "{all}");
    assert!(!all.contains("secret-node"), "{all}");
    let _ = std::fs::remove_dir_all(&base);
}

/// An include the printer config does not read is checked as KDL and
/// says so.
#[test]
fn an_include_the_printer_does_not_read_is_checked_alone() {
    let dir = temp_dir("unread");
    std::fs::write(dir.join("printer.kdl"), fixture()).unwrap();
    let s = setup_in(&dir);
    let check = |text: &str| {
        s.validate(&ValidateParams {
            target: "include:spare.kdl".into(),
            drafts: [("include:spare.kdl".to_string(), text.to_string())].into(),
        })
        .unwrap()
    };
    let v = check("anything 1\n");
    assert!(v.loads);
    assert!(
        v.diagnostics
            .iter()
            .any(|d| d.message.contains("does not include this file")),
        "{:?}",
        v.diagnostics
    );
    let v = check("a {\n");
    assert!(!v.loads, "{:?}", v.diagnostics);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A named config that is not there says to check the path.
#[test]
fn a_missing_named_config_says_to_check_the_path() {
    let dir = temp_dir("named");
    for named in [true, false] {
        let s = Setup::new(
            SetupOptions {
                config: dir.join("prnter.kdl"),
                named,
                ..SetupOptions::default()
            },
            Box::new(|c| c),
        );
        let _ = s.load();
        let st = s.state(Summary::ConfigError);
        assert_eq!(
            (st.config.kind, st.config.named),
            (ConfigKind::Missing, named)
        );
        let m = &st.config.diagnostics[0].message;
        assert_eq!(m.contains("named"), named, "{m}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `setup.state` carries whether the default password opens the port.
#[test]
fn setup_state_reports_the_default_password() {
    let dir = temp_dir("password");
    let s = setup_in(&dir);
    assert!(!s.state(Summary::Idle).default_password);
    s.set_default_password(Box::new(|| true));
    assert!(s.state(Summary::Idle).default_password);
    let v = s.handle(&SetupCall::State, Summary::Idle, &NoGate).unwrap();
    assert_eq!(v["default_password"], true);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The gate is asked right before the file changes: a job that started
/// meanwhile stops the write, and the file stays as it was.
#[test]
fn a_write_is_refused_when_a_job_started_meanwhile() {
    struct Busy(std::cell::Cell<u32>);
    impl Gate for Busy {
        fn open(&self) -> Result<(), ApiError> {
            Err(ApiError::state(Summary::Printing, "a job runs"))
        }
        fn close(&self) {
            self.0.set(self.0.get() + 1);
        }
    }
    let dir = temp_dir("gate");
    let s = setup_in(&dir);
    std::fs::write(dir.join("printer.kdl"), "// v1\n").unwrap();
    let g = Busy(std::cell::Cell::new(0));
    let e = s
        .write(
            &wp("printer", "// v2\n", Some(hash(b"// v1\n"))),
            Summary::Idle,
            &g,
        )
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::State);
    assert_eq!(g.0.get(), 0, "a refused open holds nothing to close");
    assert_eq!(
        std::fs::read_to_string(dir.join("printer.kdl")).unwrap(),
        "// v1\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// While a file is written, `job.start` is refused (the daemon's gate);
/// once it is written, the job starts.
#[test]
fn a_job_start_is_refused_while_a_config_file_is_written() {
    let r = Rig::new(10, Some(&fixture()));
    let c = r.client();
    wait(&c, 30, |d| d.summary == Summary::Idle);
    std::fs::write(r.dir.join("dwell.gcode"), "G4 P600000\n").unwrap();
    // The job is asked for while the write is in flight (its gate open).
    let during = Arc::new(std::sync::Mutex::new(None));
    let (hc, hd) = (r.client(), during.clone());
    r.setup.set_write_hook(Arc::new(move || {
        let res = hc.call(Call::JobStart(JobStartParams {
            file: "dwell.gcode".into(),
            run: None,
        }));
        *hd.lock().unwrap() = Some(res);
    }));
    let w = SetupCall::Write(wp("printer", &fixture(), Some(hash(fixture().as_bytes()))));
    call::<WriteResult>(&c, w).unwrap();
    let e = during
        .lock()
        .unwrap()
        .take()
        .expect("the hook ran")
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::State, "{e}");
    assert!(e.message.contains("being written"), "{e}");
    c.call(Call::JobStart(JobStartParams {
        file: "dwell.gcode".into(),
        run: None,
    }))
    .unwrap();
    wait(&c, 30, |d| d.summary == Summary::Printing);
    c.call(Call::JobCancel).unwrap();
}

/// A config run from a checkout's `configs/machines/` with no
/// `--include-dir`: a file found through the `configs/` above has its id
/// and is listed, read-only, as one in an include directory is.
#[test]
fn an_include_from_the_shipped_configs_above_is_listed_read_only() {
    let d = temp_dir("configs-above");
    let c = d.join("configs");
    for child in ["boards", "macros", "machines", "printers"] {
        std::fs::create_dir_all(c.join(child)).unwrap();
    }
    std::fs::write(c.join("printers/base.kdl"), fixture()).unwrap();
    std::fs::write(
        c.join("machines/printer.kdl"),
        "format-version 1\ninclude \"printers/base.kdl\"\n",
    )
    .unwrap();
    let s = Setup::new(
        SetupOptions {
            deploy: None,
            config: c.join("machines/printer.kdl"),
            board_dirs: vec![root().join("configs/boards")],
            include_dirs: vec![],
            package: None,
            data: d.join("data"),
            fw_tool: false,
            named: true,
        },
        Box::new(|c| c),
    );
    s.load().map_err(|e| e.to_string()).unwrap();
    let files = s.files().files;
    let f = files
        .iter()
        .find(|f| f.id == "include:printers/base.kdl")
        .unwrap_or_else(|| panic!("{files:?}"));
    assert!(f.exists && !f.writable, "{f:?}");
    let _ = std::fs::remove_dir_all(&d);
}

/// A draft may newly include what the loader finds through a shipped
/// `configs/`: the one above the config, and the one above an include
/// directory (reached by a file in it).
#[test]
fn a_draft_reads_from_the_shipped_configs_above() {
    let d = temp_dir("configs-draft");
    let c = d.join("configs");
    for child in ["boards", "macros", "machines", "printers"] {
        std::fs::create_dir_all(c.join(child)).unwrap();
    }
    std::fs::create_dir_all(d.join("home")).unwrap();
    std::fs::write(c.join("macros/real.kdl"), fixture()).unwrap();
    std::fs::write(
        c.join("printers/base.kdl"),
        "format-version 1\ninclude \"macros/real.kdl\"\n",
    )
    .unwrap();
    for (config, include_dirs, include) in [
        ("configs/machines/printer.kdl", vec![], "printers/base.kdl"),
        ("home/printer.kdl", vec![c.join("printers")], "base.kdl"),
    ] {
        std::fs::write(d.join(config), "format-version 1\n").unwrap();
        let s = Setup::new(
            SetupOptions {
                deploy: None,
                config: d.join(config),
                board_dirs: vec![root().join("configs/boards")],
                include_dirs,
                package: None,
                data: d.join("data"),
                fw_tool: false,
                named: true,
            },
            Box::new(|c| c),
        );
        let text = format!("format-version 1\ninclude \"{include}\"\n");
        let v = s
            .validate(&ValidateParams {
                target: "printer".into(),
                drafts: [("printer".to_string(), text.clone())].into(),
            })
            .unwrap();
        assert!(v.loads, "{config}: {:?}", v.diagnostics);
        std::fs::write(d.join(config), text).unwrap();
        let files = s.files().files;
        let f = files
            .iter()
            .find(|f| f.id == "include:macros/real.kdl")
            .unwrap_or_else(|| panic!("{config}: {files:?}"));
        assert!(!f.writable, "{f:?}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// An include of an included file is read as the loader finds it: beside
/// the file that names it, in a deployed `configs/` too.
#[test]
fn an_include_is_read_from_the_file_that_names_it() {
    let d = temp_dir("read-from");
    let c = d.join("deploy/configs");
    for child in ["boards", "macros", "machines", "printers"] {
        std::fs::create_dir_all(c.join(child)).unwrap();
    }
    let home = d.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(c.join("macros/all.kdl"), "include \"printing.kdl\"\n").unwrap();
    std::fs::write(c.join("macros/printing.kdl"), "// beside\n").unwrap();
    std::fs::write(c.join("printers/base.kdl"), "// base\n").unwrap();
    std::fs::write(d.join("secret.kdl"), "// secret\n").unwrap();
    std::fs::write(home.join("printer.kdl"), "include \"macros/all.kdl\"\n").unwrap();
    let s = Setup::new(
        SetupOptions {
            deploy: Some(d.join("deploy")),
            config: home.join("printer.kdl"),
            board_dirs: vec![],
            include_dirs: vec![],
            package: None,
            data: d.join("data"),
            fw_tool: false,
            named: true,
        },
        Box::new(|c| c),
    );
    let read = |name: &str, from: &str| {
        s.read(&ReadParams {
            id: format!("include:{name}"),
            backup: None,
            from: Some(from.into()),
        })
    };
    let all = read("macros/all.kdl", "printer").unwrap();
    assert_eq!(all.info.id, "include:macros/all.kdl");
    let p = read("printing.kdl", &all.info.id).unwrap();
    assert_eq!(
        (p.info.id.as_str(), p.text.as_str()),
        ("include:macros/printing.kdl", "// beside\n")
    );
    let b = read("../printers/base.kdl", &all.info.id).unwrap();
    assert_eq!(b.info.id, "include:printers/base.kdl");
    // Not beside the config, and nothing outside the include directories.
    assert_eq!(
        read("printing.kdl", "printer").unwrap_err().code,
        ErrorCode::NotFound
    );
    let code = |name: &str| read(name, "printer").unwrap_err().code;
    assert_eq!(code("../secret.kdl"), ErrorCode::Refused);
    assert_eq!(code("../absent.kdl"), ErrorCode::NotFound);
    // The loader's file is outside: not the shipped one that a later
    // directory has under that name.
    std::fs::create_dir_all(d.join("macros")).unwrap();
    std::fs::write(d.join("macros/all.kdl"), "// outside\n").unwrap();
    let nested = Setup::new(
        SetupOptions {
            deploy: Some(d.join("deploy")),
            config: home.join("printer.kdl"),
            board_dirs: vec![],
            include_dirs: vec![c.join("machines")],
            package: None,
            data: d.join("data"),
            fw_tool: false,
            named: true,
        },
        Box::new(|c| c),
    );
    let e = nested
        .read(&ReadParams {
            id: "include:../macros/all.kdl".into(),
            backup: None,
            from: Some("printer".into()),
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e}");
    // `..` after a link leads beside the link's target, not beside the link.
    std::fs::create_dir_all(d.join("else/deep")).unwrap();
    std::fs::write(d.join("else/x.kdl"), "// else\n").unwrap();
    std::fs::write(home.join("x.kdl"), "// home\n").unwrap();
    std::os::unix::fs::symlink(d.join("else/deep"), home.join("link")).unwrap();
    assert_eq!(code("link/../x.kdl"), ErrorCode::Refused);
    let abs = d.join("secret.kdl").display().to_string();
    assert_eq!(read(&abs, "printer").unwrap_err().code, ErrorCode::Refused);
    // A user's file of the same id would be shown in its place: refused.
    std::fs::create_dir_all(home.join("macros")).unwrap();
    std::fs::write(home.join("macros/printing.kdl"), "// mine\n").unwrap();
    assert_eq!(
        read("printing.kdl", &all.info.id).unwrap_err().code,
        ErrorCode::Refused
    );
    let _ = std::fs::remove_dir_all(&d);
}
