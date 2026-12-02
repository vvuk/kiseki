// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 3a on the simulated Ender 3 config, in virtual time, through
//! in-process clients: `files.list` and `files.delete` off the intake
//! (an `estop` is served while a file request hangs), the running job's
//! file protected, and the job journal (`interrupted` after a restart
//! mid-print, a corrupt journal ignored) (`docs/daemon-proposal.md`,
//! section 15).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{
    ApiError, Call, ErrorCode, EstopResult, FilesDeleteParams, FilesDeleteResult, FilesResult,
    GcodeRunParams, HomeParams, JobStartParams, Level, LogGetParams, LogResult, StateDoc, Summary,
};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_daemon::journal;
use kiseki_daemon::{Daemon, DaemonOptions, LocalClient};
use kiseki_gcode::testprint::{Heat, TestPrint, generate};
use kiseki_machine::sim::SimOptions;
use kiseki_time::Clock;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn config() -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers/ender3-skr-mini.kdl"),
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards")],
                include_dirs: Vec::new(),
            },
        )
        .unwrap(),
    )
}

static DIRS: AtomicU32 = AtomicU32::new(0);

fn data_dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "kiseki-daemon-files-{}-{}",
        std::process::id(),
        DIRS.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("gcode")).unwrap();
    d
}

/// A daemon on `clock` with its G-code directory and journal in `data`.
fn spawn(clock: &Clock, seed: u64, data: &Path) -> Daemon {
    spawn_sim(clock, seed, data).0
}

/// [`spawn`], with the slot holding the simulated printer while a session
/// is up.
fn spawn_sim(clock: &Clock, seed: u64, data: &Path) -> (Daemon, kiseki_daemon::SimSlot) {
    let (source, sim) = kiseki_daemon::sim_source(SimOptions {
        clock: Some(clock.clone()),
        seed,
        start: Some([100.0, 100.0, 10.0]),
        ..SimOptions::default()
    });
    let mut opts = DaemonOptions::new("ender3-skr-mini", Ok(config()), source, data.join("gcode"));
    opts.job_status_interval = Duration::from_millis(100);
    opts.journal_file = Some(data.join("job.json"));
    (Daemon::spawn(clock, opts).unwrap(), sim)
}

fn wait(c: &LocalClient, secs: u64, pred: impl FnMut(&StateDoc) -> bool) -> StateDoc {
    match c.wait_state(Duration::from_secs(secs), pred) {
        Some(d) => d,
        None => panic!("state not reached within {secs} s: {:#?}", c.state()),
    }
}

fn up(c: &LocalClient) {
    let d = wait(c, 30, |d| d.summary != Summary::Connecting);
    assert_eq!(d.summary, Summary::Idle, "{d:?}");
}

fn list(c: &LocalClient) -> Vec<String> {
    let f: FilesResult = serde_json::from_value(c.call(Call::FilesList).unwrap()).unwrap();
    f.files.into_iter().map(|f| f.name).collect()
}

fn delete(c: &LocalClient, name: &str) -> Result<FilesDeleteResult, ApiError> {
    c.call(Call::FilesDelete(FilesDeleteParams { name: name.into() }))
        .map(|v| serde_json::from_value(v).unwrap())
}

fn events(c: &LocalClient) -> Vec<(Level, String)> {
    let l: LogResult = serde_json::from_value(
        c.call(Call::LogGet(LogGetParams {
            after: None,
            limit: Some(500),
        }))
        .unwrap(),
    )
    .unwrap();
    l.events.into_iter().map(|e| (e.level, e.message)).collect()
}

/// A heated test print of `layers` layers.
fn program(layers: u32) -> String {
    generate(&TestPrint {
        layers,
        centre: [110.0, 110.0],
        radius: 8.0,
        chord: 0.4,
        heat: Some(Heat {
            bed: 60.0,
            hotend: 205.0,
        }),
    })
}

fn start_job(c: &LocalClient, file: &str) {
    c.call(Call::MachineEnable).unwrap();
    c.call(Call::MachineHome(HomeParams::default())).unwrap();
    c.call(Call::JobStart(JobStartParams { file: file.into() }))
        .unwrap();
}

/// A file request that hangs (the files thread held: a file system that
/// does not answer) delays neither an `estop` nor any other intake work;
/// the request is answered once the file system answers.
#[test]
fn estop_is_served_while_a_file_request_hangs() {
    let data = data_dir();
    std::fs::write(data.join("gcode/a.gcode"), "G28\n").unwrap();
    let clock = kiseki_time::World::new(41);
    let d = spawn(&clock, 41, &data);
    let c = d.handle().client();
    up(&c);
    d.handle().hold_files(true);
    let listing = c.send(Call::FilesList);
    let deleting = c.send(Call::FilesDelete(FilesDeleteParams {
        name: "a.gcode".into(),
    }));
    clock.sleep(Duration::from_millis(50));
    assert!(!c.answered(listing) && !c.answered(deleting));
    // The stop is answered at once, halted, while both still wait.
    let t0 = clock.now();
    let r: EstopResult =
        serde_json::from_value(c.call_within(Call::Estop, Duration::from_secs(1)).unwrap())
            .unwrap();
    assert!(r.halted, "{r:?}");
    assert!(clock.now() - t0 < Duration::from_millis(100));
    assert_eq!(c.state().unwrap().summary, Summary::Faulted);
    assert!(!c.answered(listing) && !c.answered(deleting));
    d.handle().hold_files(false);
    let l = c.wait(Some(listing), Duration::from_secs(1)).unwrap();
    assert!(l.into_result().unwrap()["files"][0]["name"] == "a.gcode");
    c.wait(Some(deleting), Duration::from_secs(1))
        .unwrap()
        .into_result()
        .unwrap();
    assert!(list(&c).is_empty());
    d.shutdown();
    let _ = std::fs::remove_dir_all(&data);
}

/// `files.delete`: refused for the running job's file (and the
/// `file_in_use` the upload asks says the same), allowed for any other
/// and for the job's file once the job has ended.
#[test]
fn delete_refuses_the_running_jobs_file() {
    let data = data_dir();
    std::fs::write(data.join("gcode/ring.gcode"), program(2)).unwrap();
    std::fs::write(data.join("gcode/other.gcode"), "G28\n").unwrap();
    std::fs::write(data.join("gcode/notes.txt"), "x").unwrap();
    let clock = kiseki_time::World::new(42);
    let d = spawn(&clock, 42, &data);
    let c = d.handle().client();
    up(&c);
    assert_eq!(list(&c), ["other.gcode", "ring.gcode"]);
    start_job(&c, "ring.gcode");
    let e = delete(&c, "ring.gcode").unwrap_err();
    assert_eq!(
        (e.code, e.summary),
        (ErrorCode::State, Some(Summary::Printing)),
        "{e:?}"
    );
    assert_eq!(
        d.handle().file_in_use("ring.gcode").map(|e| e.code),
        Some(ErrorCode::State)
    );
    assert!(d.handle().file_in_use("other.gcode").is_none());
    assert_eq!(delete(&c, "other.gcode").unwrap().name, "other.gcode");
    for (bad, code) in [
        ("notes.txt", ErrorCode::BadRequest),
        ("../ring.gcode", ErrorCode::BadRequest),
        ("missing.gcode", ErrorCode::NotFound),
    ] {
        assert_eq!(delete(&c, bad).unwrap_err().code, code, "{bad}");
    }
    c.call(Call::JobCancel).unwrap();
    wait(&c, 60, |d| d.job.is_none());
    assert!(d.handle().file_in_use("ring.gcode").is_none());
    delete(&c, "ring.gcode").unwrap();
    assert!(list(&c).is_empty());
    assert!(
        events(&c)
            .iter()
            .any(|(_, m)| m == "file other.gcode deleted by client 1")
    );
    d.shutdown();
    let _ = std::fs::remove_dir_all(&data);
}

/// The journal follows the job (`running` with its layer while it runs,
/// final at the end); a journal left `running` (the daemon killed
/// mid-print) is reported as the `interrupted` last job at the next
/// start, with a warning, and nothing runs.
#[test]
fn a_restart_mid_print_reports_the_job_interrupted() {
    let data = data_dir();
    std::fs::write(data.join("gcode/ring.gcode"), program(4)).unwrap();
    let jf = data.join("job.json");
    let clock = kiseki_time::World::new(43);
    let d = spawn(&clock, 43, &data);
    let c = d.handle().client();
    up(&c);
    assert!(c.state().unwrap().last_job.is_none());
    start_job(&c, "ring.gcode");
    wait(&c, 900, |d| d.job.as_ref().and_then(|j| j.layer) >= Some(2));
    let j: journal::Journal = serde_json::from_slice(&std::fs::read(&jf).unwrap()).unwrap();
    assert_eq!(j.status.name, "ring.gcode");
    assert_eq!(j.status.state, "running");
    assert!(j.status.layer >= Some(2), "{:?}", j.status);
    // What a killed daemon leaves behind.
    let mid = std::fs::read(&jf).unwrap();
    d.shutdown();
    // A shutdown cancels the job: the journal says so.
    let j: journal::Journal = serde_json::from_slice(&std::fs::read(&jf).unwrap()).unwrap();
    assert_eq!(j.status.state, "cancelled");
    std::fs::write(&jf, &mid).unwrap();

    let d = spawn(&clock, 44, &data);
    let c = d.handle().client();
    up(&c);
    let s = c.state().unwrap();
    assert!(s.job.is_none());
    let last = s.last_job.unwrap();
    assert_eq!(last.status.state, "interrupted");
    assert_eq!(last.status.name, "ring.gcode");
    assert!(last.status.layer >= Some(2));
    assert!(last.status.reason.unwrap().contains("running"));
    assert!(
        events(&c)
            .iter()
            .any(|(l, m)| *l == Level::Warn && m.contains("ring.gcode: interrupted")),
        "{:?}",
        events(&c)
    );
    // Nothing moves: the machine came up as after any start.
    assert_eq!(s.machine.unwrap().state, "configured");
    d.shutdown();
    // Written back as final: a further restart says the same.
    let d = spawn(&clock, 45, &data);
    let c = d.handle().client();
    up(&c);
    assert_eq!(
        c.state().unwrap().last_job.unwrap().status.state,
        "interrupted"
    );
    d.shutdown();
    let _ = std::fs::remove_dir_all(&data);
}

/// A corrupt journal (or a directory in its place) is a warning, never a
/// reason not to start; the next job writes a good one.
#[test]
fn a_corrupt_journal_does_not_stop_the_daemon() {
    let data = data_dir();
    let jf = data.join("job.json");
    std::fs::write(&jf, "{\"version\":1,\"status\":").unwrap();
    std::fs::write(data.join("gcode/one.gcode"), "G1 X20 F3000\n").unwrap();
    let clock = kiseki_time::World::new(46);
    let d = spawn(&clock, 46, &data);
    let c = d.handle().client();
    up(&c);
    assert!(c.state().unwrap().last_job.is_none());
    assert!(
        events(&c)
            .iter()
            .any(|(l, m)| *l == Level::Warn && m.starts_with("job journal unreadable")),
        "{:?}",
        events(&c)
    );
    start_job(&c, "one.gcode");
    wait(&c, 60, |d| d.job.is_none() && d.last_job.is_some());
    let j: journal::Journal = serde_json::from_slice(&std::fs::read(&jf).unwrap()).unwrap();
    assert_eq!(j.status.state, "done");
    d.shutdown();
    std::fs::remove_file(&jf).unwrap();
    std::fs::create_dir(&jf).unwrap();
    let d = spawn(&clock, 47, &data);
    let c = d.handle().client();
    up(&c);
    assert!(c.state().unwrap().last_job.is_none());
    d.shutdown();
    let _ = std::fs::remove_dir_all(&data);
}

/// Review 3a finding 1: the journal is written off the command thread. A
/// journal writer stuck in its write (a slow SD card) does not hold up the
/// job: it runs to its end; the newest record (the job's end) reaches disk
/// once the disk answers; shutdown waits for it at most
/// `JOURNAL_FLUSH_MAX`.
#[test]
fn a_stuck_journal_write_never_stalls_the_job() {
    let data = data_dir();
    std::fs::write(data.join("gcode/ring.gcode"), program(3)).unwrap();
    let jf = data.join("job.json");
    let clock = kiseki_time::World::new(44);
    let d = spawn(&clock, 44, &data);
    let h = d.handle();
    let c = d.handle().client();
    up(&c);
    h.hold_journal(true);
    start_job(&c, "ring.gcode");
    let done = wait(&c, 900, |d| {
        d.last_job
            .as_ref()
            .is_some_and(|j| j.status.state == "done")
    });
    assert_eq!(done.last_job.unwrap().status.name, "ring.gcode");
    // The writer took the first record and is still in its write.
    assert!(!jf.exists());
    let t0 = clock.now();
    d.shutdown();
    let took = clock.elapsed(t0);
    assert!(
        took >= kiseki_daemon::core::JOURNAL_FLUSH_MAX
            && took < kiseki_daemon::core::JOURNAL_FLUSH_MAX + Duration::from_secs(6),
        "{took:?}"
    );
    // The disk answers: the newest record (the end; the records between
    // were replaced, never queued) is what lands.
    h.hold_journal(false);
    let mut state = String::new();
    for _ in 0..100 {
        if let Ok(j) = std::fs::read(&jf)
            && let Ok(j) = serde_json::from_slice::<journal::Journal>(&j)
        {
            state = j.status.state;
            if state == "done" {
                break;
            }
        }
        clock.sleep(Duration::from_millis(20));
    }
    assert_eq!(state, "done");
    let _ = std::fs::remove_dir_all(&data);
}

/// Review 3a finding 2 (safety): a files thread hung inside its I/O (a
/// hung mount) does not keep the session, and so a heater target, alive
/// at shutdown: the machine is closed within the shutdown bound.
#[test]
fn shutdown_closes_the_machine_while_file_io_hangs() {
    let data = data_dir();
    std::fs::write(data.join("gcode/a.gcode"), "G28\n").unwrap();
    let clock = kiseki_time::World::new(45);
    let (d, sim) = spawn_sim(&clock, 45, &data);
    let c = d.handle().client();
    up(&c);
    c.call(Call::GcodeRun(GcodeRunParams {
        line: "M104 S200".into(),
    }))
    .unwrap();
    assert!(
        c.state()
            .unwrap()
            .heaters
            .iter()
            .any(|h| h.name == "hotend" && h.target == 200.0)
    );
    let h = d.handle();
    h.stall_files_io(true);
    let listing = c.send(Call::FilesList);
    clock.sleep(Duration::from_millis(50));
    assert!(!c.answered(listing));
    let t0 = clock.now();
    drop(c);
    d.shutdown();
    let took = clock.elapsed(t0);
    // Session closed (the simulated printer gone: every device halted,
    // heaters off) within the files thread's bound plus the close.
    assert!(sim.lock().unwrap().is_none());
    assert!(
        took < kiseki_daemon::core::SHUTDOWN_JOIN_MAX + Duration::from_secs(1),
        "{took:?}"
    );
    h.stall_files_io(false);
    let _ = std::fs::remove_dir_all(&data);
}

/// Review 3a finding 5: while an upload renames into place (its
/// reservation held), a `job.start` of that name is refused (`state`), so
/// the job never opens the old file while the name gets the new one; an
/// upload over the queued or running job's file is refused.
#[test]
fn job_start_is_refused_while_its_file_is_renamed_into_place() {
    let data = data_dir();
    std::fs::write(data.join("gcode/ring.gcode"), program(2)).unwrap();
    let clock = kiseki_time::World::new(46);
    let d = spawn(&clock, 46, &data);
    let h = d.handle();
    let c = h.client();
    up(&c);
    c.call(Call::MachineEnable).unwrap();
    c.call(Call::MachineHome(HomeParams::default())).unwrap();
    let r = h.reserve_upload("ring.gcode").unwrap();
    let e = c
        .call(Call::JobStart(JobStartParams {
            file: "ring.gcode".into(),
        }))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::State, "{e:?}");
    assert!(e.message.contains("being uploaded"), "{e:?}");
    drop(r);
    c.call(Call::JobStart(JobStartParams {
        file: "ring.gcode".into(),
    }))
    .unwrap();
    assert_eq!(
        h.reserve_upload("ring.gcode").err().map(|e| e.code),
        Some(ErrorCode::State)
    );
    assert!(h.reserve_upload("other.gcode").is_ok());
    d.shutdown();
    let _ = std::fs::remove_dir_all(&data);
}
