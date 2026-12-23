// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `setup.flash.*` through the daemon API on the simulator, in virtual
//! time, with a stand-in for `ks-fw flash` (`tests/fw-standin.sh`): the
//! preconditions, the session's end before the tool starts and its return
//! after, the tool's outcomes, the time limit, cancel, a second client, a
//! client that leaves, an emergency stop, a daemon that stops or restarts
//! while the tool runs. No board is touched: the stand-in only prints.
//!
//! The tool is a real process, so its time limit is real time; the waits
//! here poll the daemon on the virtual clock and give up after a real-time
//! bound.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use kiseki_api::setup::SetupCall;
use kiseki_api::setup_firmware::FirmwareStatus;
use kiseki_api::setup_flash::{
    FlashBoard, FlashCancelParams, FlashJob, FlashJobParams, FlashJobResult, FlashPhase, FlashPlan,
    FlashPlanParams, FlashStartParams, FlashState,
};
use kiseki_api::{
    ApiError, Call, ErrorCode, HeaterSetTargetParams, JobStartParams, StateDoc, Summary,
};
use kiseki_machine::MachineOptions;
use kiseki_machine::sim::SimOptions;
use kiseki_printer::setup::{Setup, SetupOptions};
use kiseki_printer::setup_firmware::FwHost;
use kiseki_printer::setup_flash::FlashOptions;
use kiseki_printer::{Daemon, DaemonOptions, FlashHookAt, LocalClient, SimSlot};
use kiseki_time::Clock;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

static DIRS: AtomicU32 = AtomicU32::new(0);

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn temp_dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "kiseki-setup-flash-{}-{}",
        std::process::id(),
        DIRS.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn fixture() -> String {
    std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
        .unwrap()
}

/// The stand-in, copied (executable) into `dir`.
fn standin(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let p = dir.join("ks-fw-standin");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fw-standin.sh"),
        &p,
    )
    .unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

struct Rig {
    daemon: Option<Daemon>,
    clock: Clock,
    dir: PathBuf,
    slot: SimSlot,
    keep: bool,
}

impl Rig {
    fn new(seed: u64, mode: &str) -> Rig {
        Rig::with(seed, mode, &[], FlashOptions::default(), None)
    }

    /// A `--sim --sim-flash` daemon on the fixture config in `dir` (a new
    /// one when `None`); `mismatch`: simulated devices that run another
    /// build.
    fn with(
        seed: u64,
        mode: &str,
        mismatch: &[&str],
        flash: FlashOptions,
        dir: Option<PathBuf>,
    ) -> Rig {
        let clock = kiseki_time::World::new(seed);
        let dir = dir.unwrap_or_else(temp_dir);
        std::fs::write(dir.join("printer.kdl"), fixture()).unwrap();
        let data = dir.join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("fw-standin.mode"), mode).unwrap();
        let tool = standin(&dir);
        let (source, slot, names) = kiseki_printer::sim_source_flashable(
            SimOptions {
                clock: Some(clock.clone()),
                seed,
                start: Some([100.0, 100.0, 10.0]),
                ..SimOptions::default()
            },
            mismatch.iter().map(|s| s.to_string()).collect(),
        );
        let setup = Arc::new(Setup::new(
            SetupOptions {
                deploy: None,
                config: dir.join("printer.kdl"),
                board_dirs: vec![root().join("configs/boards")],
                include_dirs: vec![root().join("configs")],
                package: None,
                data: data.clone(),
                fw_tool: true,
                named: false,
            },
            Box::new(kiseki_machine::sim::with_model_calibration),
        ));
        let on_flashed: kiseki_printer::setup_flash::OnFlashed = Arc::new(move |d: &str| {
            names.lock().unwrap().retain(|n| n != d);
        });
        setup.set_fw_host(FwHost {
            tool: Some(tool),
            tool_from: Some("option"),
            data: Some(data),
            sim: true,
            flash: FlashOptions {
                sim_allowed: true,
                on_flashed: Some(on_flashed),
                ..flash
            },
        });
        let lines = |e: kiseki_config::Error| -> Vec<String> {
            e.to_string().lines().map(String::from).collect()
        };
        let mut opts = DaemonOptions::new("printer", setup.load().map_err(lines), source, &dir);
        let s = setup.clone();
        opts.reload = Some(Box::new(move || s.load().map_err(lines)));
        opts.setup = Some(setup);
        opts.machine = MachineOptions::default();
        opts.retry = Some(Duration::from_secs(2));
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        Rig {
            daemon: Some(daemon),
            clock,
            dir,
            slot,
            keep: false,
        }
    }

    fn client(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }

    fn data(&self) -> PathBuf {
        self.dir.join("data")
    }

    fn mode(&self, m: &str) {
        std::fs::write(self.data().join("fw-standin.mode"), m).unwrap();
    }

    fn go(&self) {
        std::fs::write(self.data().join("fw-standin.go"), "").unwrap();
    }

    /// The stand-in's calls, each its arguments.
    fn calls(&self) -> Vec<Vec<String>> {
        let t = std::fs::read_to_string(self.data().join("fw-standin.args")).unwrap_or_default();
        let mut out: Vec<Vec<String>> = Vec::new();
        for l in t.lines() {
            if l == "--" {
                out.push(Vec::new());
            } else if let Some(c) = out.last_mut() {
                c.push(l.to_string());
            }
        }
        out
    }

    /// Wait (virtual time, at most `real` of real time) until `pred`.
    fn until<T>(&self, real: Duration, mut pred: impl FnMut() -> Option<T>) -> T {
        let t0 = Clock::real().now();
        loop {
            if let Some(v) = pred() {
                return v;
            }
            assert!(
                Clock::real().elapsed(t0) < real,
                "not reached within {real:?} of real time"
            );
            self.clock.sleep(Duration::from_millis(100));
        }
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
        if !self.keep {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

fn call<T: serde::de::DeserializeOwned>(c: &LocalClient, sc: SetupCall) -> Result<T, ApiError> {
    c.call(Call::Setup(sc))
        .map(|v| serde_json::from_value(v).unwrap())
}

fn plan(c: &LocalClient, device: &str) -> Result<FlashPlan, ApiError> {
    call(
        c,
        SetupCall::FlashPlan(FlashPlanParams {
            device: device.into(),
        }),
    )
}

fn start(c: &LocalClient, device: &str, hash: &str) -> Result<FlashJob, ApiError> {
    call(
        c,
        SetupCall::FlashStart(FlashStartParams {
            device: device.into(),
            plan_hash: hash.into(),
        }),
    )
}

fn job(c: &LocalClient) -> FlashJobResult {
    call(c, SetupCall::FlashJob(FlashJobParams { since: 0 })).unwrap()
}

fn status(c: &LocalClient) -> FirmwareStatus {
    call(c, SetupCall::FirmwareStatus).unwrap()
}

fn wait(c: &LocalClient, secs: u64, pred: impl FnMut(&StateDoc) -> bool) -> StateDoc {
    match c.wait_state(Duration::from_secs(secs), pred) {
        Some(d) => d,
        None => panic!("state not reached within {secs} s: {:#?}", c.state()),
    }
}

/// Idle, with a reading from every heater (a heater with none refuses a
/// flash).
fn idle(c: &LocalClient) {
    wait(c, 60, |d| {
        d.summary == Summary::Idle
            && d.machine.is_some()
            && d.heaters.iter().all(|h| h.temp.is_some())
    });
}

/// The job once it has ended.
fn ended(r: &Rig, c: &LocalClient) -> FlashJobResult {
    r.until(Duration::from_secs(60), || {
        let j = job(c);
        j.job.as_ref().is_some_and(|x| x.state.ended()).then_some(j)
    })
}

/// Plan, then start with that plan's hash.
fn flash(c: &LocalClient, device: &str) -> Result<FlashJob, ApiError> {
    let p = plan(c, device)?;
    assert!(p.ok, "{}", p.plan);
    start(c, device, &p.plan_hash)
}

/// The whole path: the plan is the tool's dry run, the session is down
/// when the tool starts, the tool is given only what the config and the
/// daemon's options say, the log is the tool's output, and the session
/// comes back with the device matching.
#[test]
fn a_flash_ends_the_session_runs_the_tool_and_brings_the_session_back() {
    let r = Rig::new(11, "ok");
    let c = r.client();
    idle(&c);
    let s = status(&c);
    assert_eq!(s.devices[0].flash_refusal, None, "{:?}", s.devices[0]);
    assert!(s.flash_job.is_none());

    let p = plan(&c, "main").unwrap();
    assert!(p.ok && p.exit == Some(0));
    assert_eq!(p.method, "katapult-usb");
    assert!(p.plan.contains("flash plan for main"), "{}", p.plan);
    assert!(p.plan.contains("nothing is touched by --dry-run"));
    assert_eq!(p.plan_hash, plan(&c, "main").unwrap().plan_hash, "stable");

    // At the tool's start: the simulated printer is gone (its devices
    // closed and released, so no heater output), the session is down.
    let down = Arc::new(AtomicBool::new(false));
    let (d2, slot) = (down.clone(), r.slot.clone());
    r.daemon
        .as_ref()
        .unwrap()
        .handle()
        .set_flash_hook(Arc::new(move || {
            d2.store(slot.lock().unwrap().is_none(), Ordering::SeqCst);
        }));
    assert!(r.slot.lock().unwrap().is_some(), "up before");
    let j = start(&c, "main", &p.plan_hash).unwrap();
    assert_eq!(j.state, FlashState::Running);
    assert_eq!(j.phase, FlashPhase::Flashing);
    assert!(!j.cancellable);
    assert_eq!(
        (j.device.as_str(), j.method.as_str()),
        ("main", "katapult-usb")
    );
    assert!(
        down.load(Ordering::SeqCst),
        "the session was up when the tool started"
    );

    let done = ended(&r, &c);
    let j = done.job.unwrap();
    assert_eq!(j.state, FlashState::Ok, "{:?}", j.message);
    assert_eq!(j.exit, Some(0));
    assert_eq!(j.matches, Some(true));
    assert!(j.running.is_some());
    assert!(
        done.lines
            .iter()
            .any(|l| l.contains("Done: verified 549 blocks"))
    );
    assert!(done.lines[0].starts_with("$ "), "{:?}", done.lines);
    idle(&c);
    assert!(r.slot.lock().unwrap().is_some(), "up after");
    assert_eq!(status(&c).flash_job.unwrap().state, FlashState::Ok);

    // Two dry runs and the flash, with fixed arguments.
    let calls = r.calls();
    assert_eq!(calls.len(), 4, "{calls:?}");
    let cfg = format!("--config={}", r.dir.join("printer.kdl").display());
    let expect = |last: &str| {
        vec![
            "flash".to_string(),
            cfg.clone(),
            "--device=main".into(),
            format!("--board-dir={}", root().join("configs/boards").display()),
            format!("--include-dir={}", root().join("configs").display()),
            last.into(),
        ]
    };
    assert_eq!(calls[0], expect("--dry-run"));
    assert_eq!(
        calls[2],
        expect("--dry-run"),
        "the plan is checked again at the start"
    );
    assert_eq!(calls[3], expect("--yes"));
    // The record was there when the tool started (it names the job, and
    // the tool by pid); it is gone now; the log stays.
    let rec: kiseki_printer::setup_flash::Record =
        serde_json::from_str(&std::fs::read_to_string(r.data().join("fw-standin.record")).unwrap())
            .unwrap();
    assert_eq!(rec.id, j.id);
    assert!(rec.pid.is_some() && rec.started_ms > 0, "{rec:?}");
    assert!(!r.data().join("flash/job.json").exists());
    assert!(r.data().join("flash/job.log").exists());
    assert_eq!(
        status(&c).flash_job.unwrap().board,
        Some(FlashBoard::Flashed)
    );
}

/// What is refused before anything is touched.
#[test]
fn a_flash_is_refused_by_device_plan_and_state() {
    let r = Rig::new(12, "ok");
    let c = r.client();
    idle(&c);
    // Client text is matched against the config, never passed on.
    let e = plan(&c, "--force-firmware-change").unwrap_err();
    assert_eq!(e.code, ErrorCode::NotFound, "{e}");
    let e = start(&c, "nope", "00").unwrap_err();
    assert_eq!(e.code, ErrorCode::NotFound, "{e}");
    let e = start(&c, &"x".repeat(65), "00").unwrap_err();
    assert_eq!(e.code, ErrorCode::BadRequest);
    // A plan that is not the tool's now.
    let p = plan(&c, "main").unwrap();
    let e = start(&c, "main", "0123").unwrap_err();
    assert_eq!(e.code, ErrorCode::Conflict, "{e}");
    std::fs::write(r.data().join("fw-standin.plan"), "  changed\n").unwrap();
    let e = start(&c, "main", &p.plan_hash).unwrap_err();
    assert_eq!(e.code, ErrorCode::Conflict, "{e}");
    // A dry run that fails.
    r.mode("dry-fail");
    let p = plan(&c, "main").unwrap();
    assert!(!p.ok && p.exit == Some(2));
    let e = start(&c, "main", &p.plan_hash).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e}");
    r.mode("ok");
    // Every refusal left the session up and the tool's flash unrun.
    assert!(r.calls().iter().all(|a| a.last().unwrap() == "--dry-run"));
    assert!(c.state().unwrap().machine.is_some());
    assert_eq!(job(&c).job.unwrap().state, FlashState::Refused);

    // Printing.
    let p = plan(&c, "main").unwrap();
    std::fs::write(r.dir.join("dwell.gcode"), "G4 P600000\n").unwrap();
    c.call(Call::JobStart(JobStartParams {
        file: "dwell.gcode".into(),
        run: None,
    }))
    .unwrap();
    wait(&c, 30, |d| d.summary == Summary::Printing);
    let e = start(&c, "main", &p.plan_hash).unwrap_err();
    assert_eq!(
        (e.code, e.summary),
        (ErrorCode::State, Some(Summary::Printing)),
        "{e}"
    );
    c.call(Call::JobCancel).unwrap();
    idle(&c);

    // A heater with a target.
    c.call(Call::HeaterSetTarget(HeaterSetTargetParams {
        heater: "hotend".into(),
        target: 120.0,
    }))
    .unwrap();
    wait(&c, 10, |d| d.heaters.iter().any(|h| h.target > 0.0));
    let e = start(&c, "main", &p.plan_hash).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused);
    assert!(e.message.contains("has a target"), "{e}");
    // A heater above 50 C with no target.
    wait(&c, 120, |d| {
        d.heaters.iter().any(|h| h.temp.is_some_and(|t| t > 60.0))
    });
    c.call(Call::HeaterSetTarget(HeaterSetTargetParams {
        heater: "hotend".into(),
        target: 0.0,
    }))
    .unwrap();
    wait(&c, 10, |d| d.heaters.iter().all(|h| h.target == 0.0));
    let e = start(&c, "main", &p.plan_hash).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused);
    assert!(e.message.contains("above 50 C"), "{e}");
    assert!(r.calls().iter().all(|a| a.last().unwrap() == "--dry-run"));
}

/// A `--sim` daemon without `--sim-flash` refuses before its tool could
/// reach a real board on this computer, and says so per device.
#[test]
fn a_sim_daemon_without_sim_flash_does_not_run_its_tool() {
    let dir = temp_dir();
    std::fs::write(dir.join("printer.kdl"), fixture()).unwrap();
    let data = dir.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let setup = Setup::new(
        SetupOptions {
            deploy: None,
            config: dir.join("printer.kdl"),
            board_dirs: vec![root().join("configs/boards")],
            include_dirs: vec![root().join("configs")],
            package: None,
            data: data.clone(),
            fw_tool: true,
            named: false,
        },
        Box::new(|c| c),
    );
    setup.set_fw_host(FwHost {
        tool: Some(standin(&dir)),
        tool_from: Some("option"),
        data: Some(data.clone()),
        sim: true,
        flash: FlashOptions::default(),
    });
    let e =
        kiseki_printer::setup_flash::plan(&setup, "main", &Clock::real(), &|| false).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused);
    assert!(e.message.contains("--sim-flash"), "{e}");
    assert!(
        !data.join("fw-standin.args").exists(),
        "the tool was not run"
    );
    let s = kiseki_printer::setup_firmware::status(&setup, &Default::default());
    assert!(
        s.devices[0]
            .flash_refusal
            .as_deref()
            .unwrap()
            .contains("--sim-flash")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The tool's outcomes, one per class of `ks-fw`'s (the stand-in prints
/// its real exit statuses and closing lines): each ends the job with what
/// it left the board in, and the session comes back each time.
#[test]
fn the_tools_outcomes_end_the_job_and_the_session_comes_back() {
    let r = Rig::new(14, "ok");
    let c = r.client();
    idle(&c);
    for (mode, state, board, exit, says) in [
        (
            "refuse",
            FlashState::Refused,
            FlashBoard::Untouched,
            Some(2),
            "Nothing was touched.",
        ),
        (
            "refuse-enter",
            FlashState::Refused,
            FlashBoard::NotWritten,
            Some(2),
            "Nothing was written.",
        ),
        (
            "fail",
            FlashState::Failed,
            FlashBoard::Unknown,
            Some(1),
            "did not come back",
        ),
        (
            "midwrite",
            FlashState::Bootloader,
            FlashBoard::Partial,
            Some(3),
            "PARTIAL image",
        ),
        (
            "flood",
            FlashState::Ok,
            FlashBoard::Flashed,
            Some(0),
            "flood line 4999",
        ),
    ] {
        r.mode(mode);
        flash(&c, "main").unwrap();
        let done = ended(&r, &c);
        let j = done.job.unwrap();
        assert_eq!(
            (j.state, j.board, j.exit),
            (state, Some(board), exit),
            "{mode}: {:?}",
            j.message
        );
        assert!(
            done.lines.iter().any(|l| l.contains(says)),
            "{mode}: {:?}",
            done.lines.iter().rev().take(5).collect::<Vec<_>>()
        );
        let m = j.message.unwrap();
        // Only a refusal with nothing touched says the old image runs.
        assert_eq!(
            m.contains("runs what it ran before"),
            board == FlashBoard::Untouched,
            "{mode}: {m}"
        );
        if board == FlashBoard::Unknown {
            assert!(m.contains("partial image"), "{mode}: {m}");
        }
        idle(&c);
    }
    // The flood's log was bounded.
    let all = job(&c);
    assert_eq!(all.lines.len(), kiseki_api::setup_flash::FLASH_LOG_LINES);
    assert!(all.dropped > 0 && all.next > all.lines.len() as u64);
    // Reading on from a line number.
    let tail: FlashJobResult = call(
        &c,
        SetupCall::FlashJob(FlashJobParams {
            since: all.next - 3,
        }),
    )
    .unwrap();
    assert_eq!(tail.lines.len(), 3);
    assert_eq!(tail.dropped, 0);
}

/// The stand-in's closing lines are `ks-fw`'s own (`kiseki-flash`), and so
/// are the daemon's copies it reads them by: none can drift.
#[test]
fn the_stand_ins_closing_lines_are_ks_fws() {
    use kiseki_printer::setup_flash as f;
    assert_eq!(f::NOTHING_TOUCHED, kiseki_flash::NOTHING_TOUCHED);
    assert_eq!(f::NOTHING_WRITTEN, kiseki_flash::NOTHING_WRITTEN);
    let script =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fw-standin.sh"))
            .unwrap();
    for line in [kiseki_flash::NOTHING_TOUCHED, kiseki_flash::NOTHING_WRITTEN] {
        assert!(
            script.contains(&format!("echo \"{line}\" >&2")),
            "the stand-in does not print `{line}`"
        );
    }
    assert!(script.contains(&format!("echo \"{}\"", f::STANDIN_MARK)));
}

/// A tool that does not end is stopped at its time limit (SIGTERM), and
/// the session comes back.
#[test]
fn a_tool_that_hangs_is_stopped_at_its_time_limit() {
    let r = Rig::with(
        15,
        "hang",
        &[],
        FlashOptions {
            time_limit: Duration::from_millis(500),
            kill_grace: Duration::from_secs(5),
            ..FlashOptions::default()
        },
        None,
    );
    let c = r.client();
    idle(&c);
    flash(&c, "main").unwrap();
    let done = ended(&r, &c);
    let j = done.job.unwrap();
    assert_eq!(j.state, FlashState::Timeout, "{:?}", j.message);
    assert_eq!(j.board, Some(FlashBoard::Unknown));
    assert!(done.lines.iter().any(|l| l.contains("SIGTERM")));
    assert!(j.message.unwrap().contains("partial image"));
    idle(&c);
}

/// While the tool runs: a second client sees the job and is refused what
/// would touch the devices or the config; cancel is refused; the client
/// that started it may leave; an emergency stop latches and the session
/// comes back halted.
#[test]
fn while_the_tool_runs_other_clients_are_refused_and_the_job_needs_no_client() {
    let r = Rig::new(16, "wait");
    let a = r.client();
    let b = r.client();
    idle(&a);
    let j = flash(&a, "main").unwrap();
    drop(a);
    // Second client.
    let e = flash(&b, "main").unwrap_err();
    assert_eq!(e.code, ErrorCode::Busy, "{e}");
    let e = start(&b, "main", "00").unwrap_err();
    assert_eq!(e.code, ErrorCode::Busy, "{e}");
    for call in [
        Call::ConfigReload,
        Call::SessionReconnect,
        Call::JobStart(JobStartParams {
            file: "x.gcode".into(),
            run: None,
        }),
        Call::HeaterSetTarget(HeaterSetTargetParams {
            heater: "bed".into(),
            target: 50.0,
        }),
    ] {
        let m = call.method();
        let e = b.call(call).unwrap_err();
        assert_eq!(e.code, ErrorCode::Busy, "{m}: {e}");
    }
    let cur = kiseki_printer::setup::hash(fixture().as_bytes());
    let e = call::<serde_json::Value>(
        &b,
        SetupCall::Write(kiseki_api::setup::WriteParams {
            id: "printer".into(),
            text: fixture(),
            base_hash: Some(cur),
            allow_errors: false,
        }),
    )
    .unwrap_err();
    assert_eq!(e.code, ErrorCode::Busy, "{e}");
    let e = call::<FlashJob>(
        &b,
        SetupCall::FlashCancel(FlashCancelParams {
            job_id: j.id.clone(),
        }),
    )
    .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused);
    assert!(e.message.contains("half written"), "{e}");
    let doc = b.state().unwrap();
    assert_eq!(doc.summary, Summary::NoDevice);
    assert!(doc.last_error.unwrap().contains("being flashed"));
    // An emergency stop: nothing to halt, the tool runs on, and the job's
    // log and the stop's event say so.
    b.call(Call::Estop).unwrap();
    let seen = job(&b);
    assert_eq!(seen.job.unwrap().state, FlashState::Running);
    assert!(
        seen.lines
            .iter()
            .any(|l| l.contains("emergency stop") && l.contains("ks-fw runs on")),
        "{:?}",
        seen.lines
    );
    r.go();
    let done = ended(&r, &b);
    assert_eq!(done.job.unwrap().state, FlashState::Ok);
    // The session comes back, halted by the latch.
    wait(&b, 60, |d| {
        d.machine.is_some() && d.summary == Summary::Faulted
    });
}

/// Cancel and an emergency stop while the job waits for the command
/// thread: nothing is touched.
#[test]
fn a_queued_job_is_cancelled_by_cancel_or_an_emergency_stop() {
    let r = Rig::new(17, "ok");
    let c = r.client();
    idle(&c);
    let h = r.daemon.as_ref().unwrap().handle();
    let m112 = Call::GcodeRun(kiseki_api::GcodeRunParams {
        line: "M112".into(),
    });
    for stop in [None, Some(Call::Estop), Some(m112)] {
        let by_estop = stop.is_some();
        let p = plan(&c, "main").unwrap();
        h.hold_commands(true);
        let id = c.send(Call::Setup(SetupCall::FlashStart(FlashStartParams {
            device: "main".into(),
            plan_hash: p.plan_hash,
        })));
        let j = r.until(Duration::from_secs(30), || {
            job(&c).job.filter(|j| !j.state.ended())
        });
        assert_eq!(j.phase, FlashPhase::Queued);
        assert!(j.cancellable);
        if let Some(stop) = stop {
            c.call(stop).unwrap();
        } else {
            let x: FlashJob = call(
                &c,
                SetupCall::FlashCancel(FlashCancelParams {
                    job_id: j.id.clone(),
                }),
            )
            .unwrap();
            assert!(!x.cancellable, "asked once");
        }
        h.hold_commands(false);
        let resp = c.wait(Some(id), Duration::from_secs(30)).unwrap();
        let e = resp.error.unwrap();
        assert_eq!(e.code, ErrorCode::Cancelled, "{e}");
        let j = job(&c).job.unwrap();
        assert_eq!(j.state, FlashState::Cancelled);
        assert!(
            r.calls().iter().all(|a| a.last().unwrap() == "--dry-run"),
            "the tool's flash never ran"
        );
        if by_estop {
            // Latched: cleared for the next round.
            c.call(Call::MachineRecover).unwrap();
        } else {
            assert!(
                c.state().unwrap().machine.is_some(),
                "the session stayed up"
            );
        }
    }
}

/// A device that runs another build: no session, and the flash is what
/// fixes it (the stand-in's success makes the simulated board run the
/// config's build).
#[test]
fn a_board_refused_at_bring_up_can_be_flashed() {
    let r = Rig::with(18, "ok", &["main"], FlashOptions::default(), None);
    let c = r.client();
    wait(&c, 30, |d| d.summary == Summary::NoDevice);
    assert_eq!(status(&c).devices[0].matches, Some(false));
    flash(&c, "main").unwrap();
    let j = ended(&r, &c).job.unwrap();
    assert_eq!(j.state, FlashState::Ok, "{:?}", j.message);
    assert_eq!(j.matches, Some(true));
    idle(&c);
}

/// The daemon stops while the tool runs: the tool runs on; the next start
/// follows it (no bring-up until it ends) and reports how it went as
/// unknown; a record whose tool ended while no daemon ran is reported too.
#[test]
fn a_daemon_restart_during_a_flash_follows_the_running_tool() {
    let mut r = Rig::new(19, "wait");
    let c = r.client();
    idle(&c);
    flash(&c, "main").unwrap();
    r.until(Duration::from_secs(30), || {
        job(&c)
            .lines
            .iter()
            .any(|l| l.contains("waiting for fw-standin.go"))
            .then_some(())
    });
    drop(c);
    let dir = r.dir.clone();
    r.keep = true;
    r.daemon.take().unwrap().shutdown();
    drop(r);
    // The tool still runs (nothing outside signalled it here; under the
    // shipped systemd unit the stop would end it too): its record names
    // it, and says the daemon stopped.
    let rec = std::fs::read_to_string(dir.join("data/flash/job.json")).unwrap();
    let rec: kiseki_printer::setup_flash::Record = serde_json::from_str(&rec).unwrap();
    assert!(rec.alive());
    assert!(rec.daemon_stopped);

    let r = Rig::with(20, "wait", &[], FlashOptions::default(), Some(dir.clone()));
    let c = r.client();
    let j = job(&c).job.unwrap();
    assert!(j.adopted && j.state == FlashState::Running, "{j:?}");
    assert_eq!(j.id, rec.id);
    // Its elapsed time counts from the tool's start, not the restart.
    assert!(j.elapsed_s > 0.0, "{j:?}");
    wait(&c, 10, |d| {
        d.summary == Summary::NoDevice
            && d.last_error
                .as_deref()
                .is_some_and(|e| e.contains("being flashed"))
    });
    assert_eq!(start(&c, "main", "00").unwrap_err().code, ErrorCode::Busy);
    r.go();
    let done = ended(&r, &c);
    let j = done.job.unwrap();
    assert_eq!(j.state, FlashState::Unknown, "{:?}", j.message);
    assert_eq!(j.board, Some(FlashBoard::Unknown));
    assert!(done.lines.iter().any(|l| l.contains("Done: verified")));
    idle(&c);
    assert!(!dir.join("data/flash/job.json").exists());
    // A new job of this run never takes the old run's id.
    r.mode("ok");
    let k = flash(&c, "main").unwrap();
    assert_ne!(k.id, rec.id);
    ended(&r, &c);
    drop(c);
    drop(r);

    // A record whose process is gone: reported at the next start.
    let dir = temp_dir();
    let flash_dir = dir.join("data/flash");
    std::fs::create_dir_all(&flash_dir).unwrap();
    std::fs::write(
        flash_dir.join("job.log"),
        "Entering Katapult\nDone: verified 9 blocks\n",
    )
    .unwrap();
    kiseki_printer::setup_flash::write_record(
        &flash_dir,
        &kiseki_printer::setup_flash::Record {
            id: "flash-7".into(),
            ..rec.clone()
        },
    )
    .unwrap();
    let mut r = Rig::with(21, "ok", &[], FlashOptions::default(), Some(dir.clone()));
    r.keep = true;
    let c = r.client();
    let done = job(&c);
    let j = done.job.unwrap();
    assert_eq!((j.id.as_str(), j.state), ("flash-7", FlashState::Unknown));
    assert_eq!(j.board, Some(FlashBoard::Unknown));
    assert!(j.message.unwrap().contains("partial image"));
    assert!(done.lines.iter().any(|l| l.contains("Done: verified 9")));
    idle(&c);
    drop(c);
    drop(r);

    // A record written before the tool's start, with no pid (the daemon
    // stopped as it started the tool): reported, never silent.
    kiseki_printer::setup_flash::write_record(
        &flash_dir,
        &kiseki_printer::setup_flash::Record {
            id: "flash-8".into(),
            pid: None,
            ticks: None,
            ..rec.clone()
        },
    )
    .unwrap();
    let mut r = Rig::with(22, "ok", &[], FlashOptions::default(), Some(dir.clone()));
    r.keep = true;
    let c = r.client();
    let j = job(&c).job.unwrap();
    assert_eq!((j.id.as_str(), j.state), ("flash-8", FlashState::Unknown));
    assert!(j.message.unwrap().contains("as it was starting"));
    idle(&c);
    drop(c);
    drop(r);

    // A record that does not read: the next start says so in its events
    // and removes it.
    std::fs::write(flash_dir.join("job.json"), "junk").unwrap();
    let r = Rig::with(23, "ok", &[], FlashOptions::default(), Some(dir));
    let c = r.client();
    idle(&c);
    assert!(!r.data().join("flash/job.json").exists());
    let log: kiseki_api::LogResult = serde_json::from_value(
        c.call(Call::LogGet(kiseki_api::LogGetParams::default()))
            .unwrap(),
    )
    .unwrap();
    assert!(
        log.events
            .iter()
            .any(|e| e.message.contains("flash record") && e.message.contains("does not read")),
        "{:?}",
        log.events.iter().map(|e| &e.message).collect::<Vec<_>>()
    );
}

/// A cancel that arrives after the last look and before the tool starts
/// (the hook runs there): the decision to start the tool and the cancel
/// are taken under one lock, so the cancel wins and the tool's flash never
/// runs; a cancel is never both taken and followed by a flash.
#[test]
fn a_cancel_just_before_the_tool_starts_wins() {
    let r = Rig::new(31, "ok");
    let c = r.client();
    idle(&c);
    let p = plan(&c, "main").unwrap();
    let h = r.daemon.as_ref().unwrap().handle();
    let c2 = r.client();
    let answer: Arc<std::sync::Mutex<Option<Result<FlashJob, ApiError>>>> = Arc::default();
    let a2 = answer.clone();
    h.set_flash_hook(Arc::new(move || {
        let id = job(&c2).job.unwrap().id;
        let x = call::<FlashJob>(
            &c2,
            SetupCall::FlashCancel(FlashCancelParams { job_id: id }),
        );
        *a2.lock().unwrap() = Some(x);
    }));
    let started = start(&c, "main", &p.plan_hash);
    let cancel = answer.lock().unwrap().take().unwrap();
    let j = ended(&r, &c).job.unwrap();
    let yes_runs = r
        .calls()
        .iter()
        .filter(|a| a.last().unwrap() == "--yes")
        .count();
    assert!(cancel.is_ok(), "{cancel:?}");
    assert_eq!(started.unwrap_err().code, ErrorCode::Cancelled);
    assert_eq!(
        (j.state, j.board),
        (FlashState::Cancelled, Some(FlashBoard::Untouched))
    );
    assert_eq!(yes_runs, 0, "the tool ran although the cancel was taken");
    idle(&c);
}

/// An emergency stop in the same place: the job ends cancelled and the
/// tool's flash never runs; the session comes back halted.
#[test]
fn an_emergency_stop_just_before_the_tool_starts_wins() {
    let r = Rig::new(32, "ok");
    let c = r.client();
    idle(&c);
    let p = plan(&c, "main").unwrap();
    let h = r.daemon.as_ref().unwrap().handle();
    let c2 = r.client();
    h.set_flash_hook(Arc::new(move || {
        c2.call(Call::Estop).unwrap();
    }));
    let started = start(&c, "main", &p.plan_hash);
    let done = ended(&r, &c);
    let j = done.job.unwrap();
    let yes_runs = r
        .calls()
        .iter()
        .filter(|a| a.last().unwrap() == "--yes")
        .count();
    assert_eq!(started.unwrap_err().code, ErrorCode::Cancelled);
    assert_eq!(j.state, FlashState::Cancelled, "{:?}", j.message);
    assert_eq!(yes_runs, 0);
    assert!(
        done.lines
            .iter()
            .any(|l| l.contains("emergency stop") && l.contains("cancelled before ks-fw starts")),
        "{:?}",
        done.lines
    );
    wait(&c, 60, |d| {
        d.machine.is_some() && d.summary == Summary::Faulted
    });
}

/// A daemon that stops while the start's own dry run runs (the `checking`
/// phase, session still up): the dry run is killed at once and the daemon
/// takes the session down in its usual time, not after the dry run.
#[test]
fn a_daemon_stop_during_checking_kills_the_dry_run() {
    use std::os::unix::fs::PermissionsExt as _;
    let mut r = Rig::new(33, "ok");
    let c = r.client();
    idle(&c);
    let p = plan(&c, "main").unwrap();
    // From now on every dry run takes 30 s (the wrapper replaces the tool).
    let real = r.dir.join("ks-fw-standin");
    let inner = r.dir.join("ks-fw-inner");
    std::fs::rename(&real, &inner).unwrap();
    std::fs::write(
        &real,
        format!(
            "#!/bin/sh\ncase \"$*\" in *--dry-run*) sleep 30;; esac\nexec {} \"$@\"\n",
            inner.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
    let _id = c.send(Call::Setup(SetupCall::FlashStart(FlashStartParams {
        device: "main".into(),
        plan_hash: p.plan_hash,
    })));
    r.until(Duration::from_secs(10), || {
        job(&c).job.filter(|j| j.phase == FlashPhase::Checking)
    });
    let t0 = Clock::real().now();
    r.daemon.take().unwrap().shutdown();
    let took = Clock::real().elapsed(t0);
    assert!(took < Duration::from_secs(8), "shutdown took {took:?}");
    assert!(r.slot.lock().unwrap().is_none(), "the session is down");
    assert!(
        r.calls().iter().all(|a| a.last().unwrap() == "--dry-run"),
        "the tool's flash never ran"
    );
    assert!(!r.data().join("flash/job.json").exists());
}

/// While a flash job holds the devices, firmware images are not imported
/// (what is flashed is what was planned); while images are imported, a
/// flash does not start.
#[test]
fn image_imports_and_flashes_exclude_each_other() {
    let r = Rig::new(34, "wait");
    let c = r.client();
    idle(&c);
    let h = r.daemon.as_ref().unwrap().handle();
    // An import holds the flash off.
    let p = plan(&c, "main").unwrap();
    let gate = h.images_gate().unwrap();
    let e = start(&c, "main", &p.plan_hash).unwrap_err();
    assert_eq!(e.code, ErrorCode::Busy, "{e}");
    assert!(e.message.contains("images are being imported"), "{e}");
    drop(gate);
    // A flash holds imports off.
    flash(&c, "main").unwrap();
    let e = h.images_gate().err().unwrap();
    assert_eq!(e.code, ErrorCode::Busy, "{e}");
    r.go();
    ended(&r, &c);
    assert!(h.images_gate().is_ok());
}

/// The dry run's own method must be one the daemon drives, and the one it
/// chose: a plan for a debug probe is refused with the by-hand route, and
/// the tool's flash never runs.
#[test]
fn a_plan_for_a_method_the_daemon_does_not_drive_is_refused() {
    let r = Rig::new(35, "dry-probe");
    let c = r.client();
    idle(&c);
    let e = plan(&c, "main").unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e}");
    assert!(e.message.contains("by hand"), "{e}");
    assert!(e.message.contains("`katapult-usb`") || e.message.contains("another method"));
    assert!(r.calls().iter().all(|a| a.last().unwrap() == "--dry-run"));
}

/// Under `--sim --sim-flash` the daemon runs only a stand-in: a tool whose
/// dry run does not say it touches no board (a real `ks-fw`) is refused
/// before its flash could reach a real board.
#[test]
fn a_sim_daemon_runs_only_a_stand_in() {
    use std::os::unix::fs::PermissionsExt as _;
    let r = Rig::new(36, "ok");
    let c = r.client();
    idle(&c);
    let tool = r.dir.join("ks-fw-standin");
    std::fs::write(
        &tool,
        "#!/bin/sh\necho \"$@\" >> \"$KISEKI_DATA/real.args\"\necho 'flash plan for main:'\n\
         echo '  method        katapult (bootloader katapult, USB link)'\nexit 0\n",
    )
    .unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    let e = plan(&c, "main").unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e}");
    assert!(e.message.contains("stand-in"), "{e}");
    let runs = std::fs::read_to_string(r.data().join("real.args")).unwrap();
    assert!(
        runs.lines().all(|l| l.ends_with("--dry-run")),
        "only the dry run ran: {runs}"
    );
}

/// A device that does not answer at the session's end (here the flashed
/// board itself, muted on the link just before the end: its link works,
/// its answers never come) stops the flash through the machine's own
/// per-device report: nothing touched, the device named, the session
/// comes back. A link that works but did not confirm is never taken for
/// a device that is gone.
#[test]
fn a_session_end_not_confirmed_stops_the_flash() {
    let r = Rig::new(37, "ok");
    let c = r.client();
    idle(&c);
    let h = r.daemon.as_ref().unwrap().handle();
    let slot = r.slot.clone();
    h.set_flash_hook_at(
        FlashHookAt::SessionEnd,
        Arc::new(move || {
            if let Some(sim) = slot.lock().unwrap().as_ref() {
                sim.device(0).mute(true);
            }
        }),
    );
    let e = flash(&c, "main").unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e}");
    assert!(e.message.contains("not confirmed"), "{e}");
    assert!(e.message.contains("device `main` did not confirm"), "{e}");
    assert!(e.message.contains("release not confirmed"), "{e}");
    let j = job(&c).job.unwrap();
    assert_eq!(
        (j.state, j.board),
        (FlashState::Refused, Some(FlashBoard::Untouched))
    );
    assert!(r.calls().iter().all(|a| a.last().unwrap() == "--dry-run"));
    // The next session (a new simulated board) answers again.
    h.set_flash_hook_at(FlashHookAt::SessionEnd, Arc::new(|| {}));
    idle(&c);
    flash(&c, "main").unwrap();
    assert_eq!(ended(&r, &c).job.unwrap().state, FlashState::Ok);
    idle(&c);
}

/// A heater that becomes hot after the intake took the job (the intake
/// checked the published look; the command thread checks the machine
/// itself again): the job is refused there, and the tool's flash never
/// runs.
#[test]
fn a_heater_hot_after_the_intake_refuses_the_flash() {
    let r = Rig::new(39, "ok");
    let c = r.client();
    idle(&c);
    let p = plan(&c, "main").unwrap();
    let h = r.daemon.as_ref().unwrap().handle();
    h.hold_commands(true);
    let _id = c.send(Call::Setup(SetupCall::FlashStart(FlashStartParams {
        device: "main".into(),
        plan_hash: p.plan_hash,
    })));
    r.until(Duration::from_secs(10), || {
        job(&c).job.filter(|j| j.phase == FlashPhase::Queued)
    });
    {
        let g = r.slot.lock().unwrap();
        let th = g.as_ref().unwrap().device(0).thermal();
        let mut t = th.lock().unwrap();
        for pl in &mut t.plants {
            pl.block = 120.0;
            pl.sensor = 120.0;
        }
    }
    r.until(Duration::from_secs(20), || {
        c.state()
            .unwrap()
            .heaters
            .iter()
            .any(|x| x.temp.is_some_and(|t| t > 60.0))
            .then_some(())
    });
    h.hold_commands(false);
    let j = ended(&r, &c).job.unwrap();
    assert_eq!(
        (j.state, j.board),
        (FlashState::Refused, Some(FlashBoard::Untouched)),
        "{:?}",
        j.message
    );
    assert!(
        j.message.as_deref().unwrap_or("").contains("let it cool"),
        "{:?}",
        j.message
    );
    assert!(r.calls().iter().all(|a| a.last().unwrap() == "--dry-run"));
}

/// A record that cannot be written refuses the flash before the tool
/// starts (a daemon restart could not find the flash otherwise): nothing
/// touched, the session comes back.
#[test]
fn a_flash_record_that_cannot_be_written_refuses_the_flash() {
    let r = Rig::new(40, "ok");
    let c = r.client();
    idle(&c);
    // The record is written through `job.json.tmp`: a directory there
    // makes the write fail.
    std::fs::create_dir_all(r.data().join("flash/job.json.tmp")).unwrap();
    let e = flash(&c, "main").unwrap_err();
    assert_eq!(e.code, ErrorCode::Io, "{e}");
    assert!(e.message.contains("record could not be written"), "{e}");
    let j = job(&c).job.unwrap();
    assert_eq!(
        (j.state, j.board),
        (FlashState::Failed, Some(FlashBoard::Untouched))
    );
    assert!(r.calls().iter().all(|a| a.last().unwrap() == "--dry-run"));
    idle(&c);
}

/// A daemon stop taken after the decision to start the tool and before
/// its start: no tool is started (under the shipped unit one born after
/// the stop's SIGTERM would run on unsignalled); the job ends cancelled,
/// nothing touched, and no record is left.
#[test]
fn a_daemon_stop_after_the_decision_starts_no_tool() {
    let r = Rig::new(42, "ok");
    let c = r.client();
    idle(&c);
    let h = r.daemon.as_ref().unwrap().handle();
    let h2 = h.clone();
    h.set_flash_hook_at(FlashHookAt::Spawn, Arc::new(move || h2.mark_stopping()));
    let e = flash(&c, "main").unwrap_err();
    assert_eq!(e.code, ErrorCode::Cancelled, "{e}");
    let j = job(&c).job.unwrap();
    assert_eq!(
        (j.state, j.board),
        (FlashState::Cancelled, Some(FlashBoard::Untouched))
    );
    assert!(r.calls().iter().all(|a| a.last().unwrap() == "--dry-run"));
    assert!(!r.data().join("flash/job.json").exists());
}

/// A flash adopted after a restart keeps its time limit from the tool's
/// own start, counted on the computer's uptime: a tool that has run 2 s
/// of a 3 s limit is stopped about 1 s after the adoption, and its
/// elapsed time counts from its start.
#[test]
fn an_adopted_flash_keeps_its_deadline() {
    use kiseki_printer::setup_flash as f;
    let dir = temp_dir();
    let flash_dir = dir.join("data/flash");
    std::fs::create_dir_all(&flash_dir).unwrap();
    let child = f::spawn(
        Path::new("/bin/sh"),
        &["-c".into(), "echo flashing; exec sleep 60".into()],
        None,
        &f::log_path(&flash_dir),
    )
    .unwrap();
    let pid = child.id();
    f::write_record(
        &flash_dir,
        &f::Record {
            id: "flash-old-1".into(),
            device: "main".into(),
            method: "katapult-usb".into(),
            pid: Some(pid),
            ticks: f::start_ticks(pid),
            boot: f::boot_id(),
            // The wall clock says it has just started: not what counts.
            started_ms: f::wall_ms(),
            daemon_stopped: true,
            stuck: false,
        },
    )
    .unwrap();
    Clock::real().sleep(Duration::from_secs(2));
    let t0 = Clock::real().now();
    let r = Rig::with(
        38,
        "ok",
        &[],
        FlashOptions {
            time_limit: Duration::from_secs(3),
            kill_grace: Duration::from_secs(5),
            ..FlashOptions::default()
        },
        Some(dir),
    );
    let c = r.client();
    let done = ended(&r, &c);
    let took = Clock::real().elapsed(t0);
    let j = done.job.unwrap();
    assert_eq!(j.state, FlashState::Timeout, "{:?}", j.message);
    assert!(j.elapsed_s >= 2.0, "{}", j.elapsed_s);
    assert!(took < Duration::from_secs(3), "stopped after {took:?}");
    assert!(done.lines.iter().any(|l| l.contains("SIGTERM")));
    let mut child = child;
    let _ = child.wait();
    idle(&c);
}

/// A tool adopted from a record whose wall-clock start lies far back (an
/// RTC-less computer whose clock NTP stepped forward after the flash
/// started) or that has none (an older record): its time limit counts on
/// the uptime from its real start, so the daemon does not stop a healthy
/// flash; both are followed to their own end with no signal.
#[test]
fn an_adopted_flash_is_not_stopped_by_a_wall_clock_step() {
    use kiseki_printer::setup_flash as f;
    for (seed, started) in [(43, Some(f::wall_ms() - 3_600_000)), (44, None)] {
        let dir = temp_dir();
        let flash_dir = dir.join("data/flash");
        std::fs::create_dir_all(&flash_dir).unwrap();
        let child = f::spawn(
            Path::new("/bin/sh"),
            &["-c".into(), "echo writing; sleep 2; echo Done".into()],
            None,
            &f::log_path(&flash_dir),
        )
        .unwrap();
        let pid = child.id();
        let ticks = f::start_ticks(pid).unwrap();
        let boot = f::boot_id().unwrap();
        let started = started.map_or(String::new(), |s| format!(r#","started_ms":{s}"#));
        std::fs::write(
            flash_dir.join("job.json"),
            format!(
                r#"{{"id":"flash-old-{seed}","device":"main","method":"katapult-usb","pid":{pid},"ticks":{ticks},"boot":"{boot}"{started}}}"#
            ),
        )
        .unwrap();
        let r = Rig::with(seed, "ok", &[], FlashOptions::default(), Some(dir));
        let c = r.client();
        let done = ended(&r, &c);
        let j = done.job.unwrap();
        assert_eq!(j.state, FlashState::Unknown, "{seed}: {:?}", j.message);
        assert!(
            !done.lines.iter().any(|l| l.contains("SIGTERM")),
            "{seed}: {:?}",
            done.lines
        );
        assert!(done.lines.iter().any(|l| l == "Done"), "{:?}", done.lines);
        let mut child = child;
        let _ = child.wait();
        idle(&c);
    }
}

/// A tool that does not end after SIGTERM and SIGKILL (here one the
/// signals do not reach) holds the board: the session stays down and a
/// new flash is refused while it lives, its record stays (marked) so that
/// a daemon restart holds the session too, and once it ends the session
/// comes up and the record goes.
#[test]
fn a_tool_that_cannot_be_stopped_holds_the_session_across_a_restart() {
    let opts = || FlashOptions {
        time_limit: Duration::from_secs(1),
        kill_grace: Duration::from_millis(300),
        ..FlashOptions::default()
    };
    let mut r = Rig::with(45, "wait", &[], opts(), None);
    let c = r.client();
    idle(&c);
    r.daemon.as_ref().unwrap().handle().flash_tool_deaf(true);
    flash(&c, "main").unwrap();
    let j = ended(&r, &c).job.unwrap();
    assert_eq!(j.state, FlashState::Timeout, "{:?}", j.message);
    let held = |c: &LocalClient| {
        wait(c, 20, |d| {
            d.summary == Summary::NoDevice
                && d.last_error
                    .as_deref()
                    .is_some_and(|e| e.contains("could not be stopped"))
        })
    };
    held(&c);
    let e = start(&c, "main", "00").unwrap_err();
    assert_eq!(e.code, ErrorCode::Busy, "{e}");
    assert!(e.message.contains("could not be stopped"), "{e}");
    let rec: kiseki_printer::setup_flash::Record =
        serde_json::from_str(&std::fs::read_to_string(r.data().join("flash/job.json")).unwrap())
            .unwrap();
    assert!(rec.stuck && rec.alive(), "{rec:?}");
    // A restart: the next daemon holds the session for it as well.
    drop(c);
    let dir = r.dir.clone();
    r.keep = true;
    r.daemon.take().unwrap().shutdown();
    drop(r);
    let r = Rig::with(46, "wait", &[], opts(), Some(dir));
    let c = r.client();
    held(&c);
    assert_eq!(job(&c).job.unwrap().state, FlashState::Timeout);
    assert_eq!(start(&c, "main", "00").unwrap_err().code, ErrorCode::Busy);
    // It ends: the session comes up, the record is gone, a flash runs.
    r.go();
    idle(&c);
    assert!(!r.data().join("flash/job.json").exists());
    r.mode("ok");
    flash(&c, "main").unwrap();
    assert_eq!(ended(&r, &c).job.unwrap().state, FlashState::Ok);
}

/// A record that names no process (the daemon stopped between the tool's
/// start and the record's second write) finds the running tool by its job
/// id: the bring-up waits for it, and the job is never called ended while
/// it runs.
#[test]
fn a_record_without_a_pid_follows_the_tool_by_its_job_id() {
    use kiseki_printer::setup_flash as f;
    let dir = temp_dir();
    let flash_dir = dir.join("data/flash");
    std::fs::create_dir_all(&flash_dir).unwrap();
    let id = format!("flash-nopid-{}", std::process::id());
    let go = dir.join("go");
    let mut child = f::spawn_job(
        Path::new("/bin/sh"),
        &[
            "-c".into(),
            format!(
                "echo writing; while [ ! -e {} ]; do sleep 0.02; done; echo Done",
                go.display()
            )
            .into(),
        ],
        None,
        &f::log_path(&flash_dir),
        Some(&id),
    )
    .unwrap();
    f::write_record(
        &flash_dir,
        &f::Record {
            id: id.clone(),
            device: "main".into(),
            method: "katapult-usb".into(),
            pid: None,
            ticks: None,
            boot: f::boot_id(),
            started_ms: f::wall_ms(),
            daemon_stopped: false,
            stuck: false,
        },
    )
    .unwrap();
    let r = Rig::with(47, "ok", &[], FlashOptions::default(), Some(dir));
    let c = r.client();
    let j = job(&c).job.unwrap();
    assert!(j.adopted && j.state == FlashState::Running, "{j:?}");
    assert_eq!(j.id, id);
    wait(&c, 10, |d| {
        d.summary == Summary::NoDevice
            && d.last_error
                .as_deref()
                .is_some_and(|e| e.contains("being flashed"))
    });
    std::fs::write(&go, "").unwrap();
    let done = ended(&r, &c);
    assert_eq!(done.job.unwrap().state, FlashState::Unknown);
    assert!(done.lines.iter().any(|l| l == "Done"), "{:?}", done.lines);
    let _ = child.wait();
    idle(&c);
}

/// A tool that does not end after SIGTERM and SIGKILL (a process stuck in
/// the kernel; here one the signals do not reach) is no longer waited
/// for: the watch returns, so the command thread is free again.
#[test]
fn a_tool_that_cannot_be_stopped_is_no_longer_waited_for() {
    use kiseki_printer::setup_flash as f;
    let d = temp_dir();
    let log = f::log_path(&d);
    let mut child = f::spawn(
        Path::new("/bin/sh"),
        &["-c".into(), "echo stuck; exec sleep 60".into()],
        None,
        &log,
    )
    .unwrap();
    let pid = child.id();
    let mut proc = f::Proc::Deaf {
        pid,
        ticks: f::start_ticks(pid).unwrap(),
    };
    let jobs = std::sync::Mutex::new(f::Jobs::default());
    let mut tail = f::LogTail::new(log);
    let w = f::watch(
        &mut proc,
        &mut tail,
        &jobs,
        &Clock::real(),
        Duration::from_millis(100),
        Duration::from_millis(200),
        &|| false,
    );
    assert_eq!(w, f::Watched::Unstoppable);
    let v = jobs.lock().unwrap().view(0, Clock::real().now());
    assert!(
        v.lines
            .iter()
            .any(|l| l.contains("did not end after SIGKILL"))
    );
    let (state, board, m) = f::outcome(w, false, &v.lines);
    assert_eq!((state, board), (FlashState::Timeout, FlashBoard::Unknown));
    assert!(m.contains("no longer waits"), "{m}");
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&d);
}
