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
use kiseki_printer::setup::{BACKUPS_KEPT, Setup, SetupOptions, hash};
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
            config: dir.join("printer.kdl"),
            board_dirs: vec![root().join("configs/boards")],
            include_dirs: vec![root().join("configs")],
            package: None,
            data: dir.join("data"),
            fw_tool: false,
        },
        Box::new(kiseki_machine::sim::with_model_calibration),
    ))
}

struct Rig {
    daemon: Option<Daemon>,
    dir: PathBuf,
    sim: SimSlot,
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
        opts.setup = Some(setup);
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        Rig {
            daemon: Some(daemon),
            dir,
            sim,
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
    );
    assert!(gone.is_ok(), "{gone:?}");
    assert!(!dir.join("parts/extra.kdl").exists());
    assert_eq!(
        s.delete(
            &DeleteParams {
                id: "printer".into(),
                base_hash: base
            },
            Summary::Idle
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
        )
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e}");
    // A backup name is a name, not a path.
    let e = s
        .read(&ReadParams {
            id: "printer".into(),
            backup: Some("../../printer.kdl".into()),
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
                    config: p.clone(),
                    board_dirs: vec![root().join("configs/boards"), root().join("configs/sim")],
                    include_dirs: vec![root().join("configs")],
                    package: None,
                    data: std::env::temp_dir(),
                    fw_tool: false,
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
