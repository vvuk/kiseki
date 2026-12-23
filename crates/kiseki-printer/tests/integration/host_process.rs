// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Extension hosts as real processes (`src/core_host.rs`): the daemon in
//! virtual time starts the program of `test-plugin/main.rs`, built with the
//! client crate, and stops it, loses it and starts it again. Those on a
//! real clock are at the end.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::ext::{ExtRestartParams, HostStatus, MotionPositionResult};
use kiseki_api::{
    ApiError, Call, ErrorCode, GcodeRunParams, HomeParams, JobStartParams, LogGetParams, LogResult,
    OutputResult, Summary,
};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::{CRASH_LIMIT, Daemon, DaemonOptions, HostLimits, LocalClient, SimSlot};
use kiseki_time::Clock;
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The plugin `tune` with the option `start`; `program` is what stands at
/// `bin/tune` in its directory.
fn config(dir: &Path, start: &str, program: &Path) -> PrinterConfig {
    let bin = dir.join("tune/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let _ = std::fs::remove_file(bin.join("tune"));
    std::os::unix::fs::symlink(program, bin.join("tune")).unwrap();
    std::fs::write(
        dir.join("tune/plugin.kdl"),
        r#"plugin "tune" version="1.0" api=0 license="MPL-2.0"
extension exec="bin/tune"
needs "motion" "driver-registers" "driver-write"
command "TUNE" {
    param "N" type="number" default=3 min=0 max=1000
    param "MODE" type="string" default="moves"
}
option "start" type="string" default="ok"
"#,
    )
    .unwrap();
    let node = format!("plugin \"tune\" path=\"tune\" {{\n    start \"{start}\"\n}}\n");
    load(dir, if start == "none" { "" } else { &node })
}

pub(crate) fn load(dir: &Path, plugins: &str) -> PrinterConfig {
    load_on(dir, "ender3-skr-mini-test-fixture.kdl", plugins)
}

/// The printer config `base` with `plugins`.
pub(crate) fn load_on(dir: &Path, base: &str, plugins: &str) -> PrinterConfig {
    std::fs::write(
        dir.join("top.kdl"),
        format!("format-version 1\ninclude \"{base}\"\n{plugins}"),
    )
    .unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cfg = PrinterConfig::load(
        dir.join("top.kdl"),
        &LoadOptions {
            board_dirs: vec![root.join("configs/boards"), root.join("configs/sim")],
            include_dirs: vec![root.join("configs/printers"), root.join("configs/sim")],
            ..Default::default()
        },
    )
    .unwrap();
    kiseki_machine::sim::with_model_calibration(cfg)
}

pub(crate) fn plugin() -> &'static Path {
    static CHECKED: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    CHECKED.get_or_init(|| {
        let own = Path::new(env!("CARGO_MANIFEST_DIR")).join("test-plugin/main.rs");
        let record = own.with_file_name("record.rs");
        let p = program(env!("CARGO_BIN_EXE_test-plugin").into(), own);
        not_older(p, vec![record])
    })
}

/// A shared library that the build of the workspace's tests made as the
/// example `name` of `kiseki-stage`.
pub(crate) fn library(name: &str) -> PathBuf {
    let p = beside_the_tests(&format!("examples/lib{name}.so"));
    let sources = sources_of(&format!("lib{name}"));
    not_older(p, sources)
}

/// The program `p` of a plugin, built from `main` and the client crate.
pub(crate) fn program(p: PathBuf, main: PathBuf) -> PathBuf {
    not_older(p, sources_of_program(main))
}

/// The sources of a plugin's program whose own is `main`. Cargo lists none for
/// a program that the tests only use. The example `tune` of the client crate
/// has the same crates; its own file is in no other program.
fn sources_of_program(main: PathBuf) -> Vec<PathBuf> {
    let mut sources = sources_of("tune");
    let all = sources.len();
    sources.retain(|s| !s.ends_with("examples/tune/main.rs"));
    assert_eq!(
        sources.len() + 1,
        all,
        "the example's own file: {sources:?}"
    );
    sources.push(main);
    sources
}

/// A program is compared with what it is built from and nothing else, and one
/// that is older than any of it is refused.
#[test]
fn a_stale_program_is_refused() {
    let own = Path::new(env!("CARGO_MANIFEST_DIR")).join("test-plugin/main.rs");
    let sources = sources_of_program(own.clone());
    let has = |end: &str| sources.iter().any(|s| s.ends_with(end));
    assert!(has("kiseki-ext/src/lib.rs") && has("kiseki-api/src/lib.rs"));
    assert!(
        sources.contains(&own) && !has("tune/main.rs"),
        "{sources:?}"
    );

    let dir = std::env::temp_dir().join(format!("kiseki-stale-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let [source, built] = ["source", "built"].map(|n| dir.join(n));
    std::fs::write(&source, "").unwrap();
    std::fs::write(&built, "").unwrap();
    not_older(built.clone(), vec![source.clone()]);
    // Changed after the build, with its old file time put back.
    let old = std::fs::metadata(&source).unwrap().modified().unwrap();
    // The file system's clock is coarse.
    #[allow(clippy::disallowed_methods)]
    std::thread::sleep(Duration::from_millis(50));
    let f = std::fs::File::create(&source).unwrap();
    f.set_modified(old).unwrap();
    let stale = std::panic::catch_unwind(|| not_older(built, vec![source]));
    let _ = std::fs::remove_dir_all(dir);
    let why = *stale.unwrap_err().downcast::<String>().unwrap();
    assert!(why.contains("is older than"), "{why}");
}

/// `name` below the directory in which cargo puts what it builds for tests.
pub(crate) fn beside_the_tests(name: &str) -> PathBuf {
    Path::new(env!("CARGO_BIN_EXE_test-plugin")).with_file_name(name)
}

/// The sources of an example, those of the workspace's own crates that it
/// depends on included: cargo writes them beside it.
fn sources_of(example: &str) -> Vec<PathBuf> {
    let p = beside_the_tests(&format!("examples/{example}.d"));
    let list = std::fs::read_to_string(&p)
        .unwrap_or_else(|e| panic!("{}: {e}: build the workspace's tests", p.display()));
    let (_, sources) = list.trim_end().split_once(": ").unwrap();
    // A space in a path is written `\ `.
    let sources = sources.replace("\\ ", "\0");
    let each = sources.split(' ').map(|s| s.replace('\0', " ").into());
    each.collect()
}

/// `p`, which must be younger than every one of `sources`. A build of one
/// package alone leaves the files of the others as they were, and cargo takes a
/// source with an old file time for unchanged: a test would pass on code that is
/// not there any more. The time looked at is that of the last change of any
/// kind (`ctime`), which nothing sets back.
fn not_older(p: PathBuf, sources: Vec<PathBuf>) -> PathBuf {
    use std::os::unix::fs::MetadataExt as _;
    let of = |p: &Path| std::fs::metadata(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    let made = of(&p);
    for s in sources {
        let m = of(&s);
        assert!(
            (m.ctime(), m.ctime_nsec()) <= (made.mtime(), made.mtime_nsec()),
            "{} is older than {}: `touch` that file and build the workspace's tests",
            p.display(),
            s.display()
        );
    }
    p
}

/// For the tests of a hang, which wait it out in real time. Everything
/// else runs with the daemon's own limits, so that a slow start of a process
/// on a loaded machine is no hang.
const HASTY: HostLimits = HostLimits {
    in_session: Duration::from_millis(1500),
    idle: Duration::from_secs(5),
};

pub(crate) struct Rig {
    pub(crate) clock: Clock,
    pub(crate) daemon: Option<Daemon>,
    pub(crate) dir: PathBuf,
    /// What a `config.reload` loads.
    pub(crate) next: Arc<Mutex<PrinterConfig>>,
    /// The simulated printer.
    pub(crate) sim: SimSlot,
    /// The plugin that [`Self::host`] looks for.
    pub(crate) plugin: &'static str,
    /// Every process seen.
    pub(crate) pids: Mutex<Vec<u32>>,
}

impl Rig {
    /// Up and homed.
    fn up(clock: Clock, tag: &str, start: &str, program: &Path) -> (Rig, LocalClient) {
        Self::limited(clock, tag, start, program, HostLimits::default())
    }

    fn limited(
        clock: Clock,
        tag: &str,
        start: &str,
        program: &Path,
        limits: HostLimits,
    ) -> (Rig, LocalClient) {
        let dir = std::env::temp_dir().join(format!("kiseki-host-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("gcode")).unwrap();
        let cfg = config(&dir, start, program);
        Self::with(clock, dir, cfg, limits)
    }

    pub(crate) fn with(
        clock: Clock,
        dir: PathBuf,
        cfg: PrinterConfig,
        limits: HostLimits,
    ) -> (Rig, LocalClient) {
        let (source, sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        });
        let next = Arc::new(Mutex::new(cfg.clone()));
        let mut opts = DaemonOptions::new("host", Ok(cfg), source, dir.join("gcode"));
        let n = next.clone();
        opts.reload = Some(Box::new(move || Ok(n.lock().unwrap().clone())));
        opts.run_plugins = Some(limits);
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        let r = Rig {
            clock,
            daemon: Some(daemon),
            dir,
            next,
            sim,
            plugin: "tune",
            pids: Mutex::default(),
        };
        let c = r.client();
        // Homing takes too long on a real clock.
        if r.clock.is_virtual() {
            ready(&c);
        } else {
            idle(&c);
        }
        (r, c)
    }

    pub(crate) fn client(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }

    /// The host in the state document.
    pub(crate) fn host(&self, c: &LocalClient) -> Value {
        self.clock.sleep(Duration::from_millis(300));
        let v = c.state().unwrap().ext.get("hosts").cloned();
        let h = v.map(|v| v[self.plugin].clone()).unwrap_or_default();
        if let Some(p) = h["pid"].as_u64() {
            self.pids.lock().unwrap().push(u32::try_from(p).unwrap());
        }
        h
    }

    /// Wait for the host to be in `state`.
    pub(crate) fn wait(&self, c: &LocalClient, state: HostStatus) -> Value {
        let want = serde_json::to_value(state).unwrap();
        for _ in 0..200 {
            let h = self.host(c);
            if h["state"] == want {
                return h;
            }
        }
        panic!("not {want}: {}\n{}", self.host(c), log(c).join("\n"));
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let failed = std::thread::panicking();
        if let Some(d) = self.daemon.take() {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| d.shutdown()));
            assert!(failed || r.is_ok(), "the shutdown failed");
        }
        let _ = std::fs::remove_dir_all(&self.dir);
        // No process is left, not even a zombie.
        for p in self.pids.get_mut().unwrap() {
            if running(*p) {
                kill(*p);
                assert!(failed, "process {p} was left");
            }
        }
    }
}

pub(crate) fn running(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

/// SIGKILL, and wait until it has died.
pub(crate) fn kill(pid: u32) {
    let id = nix::unistd::Pid::from_raw(i32::try_from(pid).unwrap());
    let _ = nix::sys::signal::kill(id, nix::sys::signal::Signal::SIGKILL);
    for _ in 0..500 {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(s) if !s.contains(") Z ") => Clock::real().sleep(Duration::from_millis(5)),
            _ => return,
        }
    }
    panic!("process {pid} does not die");
}

pub(crate) fn idle(c: &LocalClient) {
    c.wait_state(Duration::from_secs(30), |d| d.summary == Summary::Idle)
        .expect("idle");
}

pub(crate) fn ready(c: &LocalClient) {
    idle(c);
    c.call(Call::MachineEnable).unwrap();
    c.call(Call::MachineHome(HomeParams { axes: Vec::new() }))
        .unwrap();
    run(c, "G1 X10 Y100 Z10 F6000").unwrap();
}

pub(crate) fn line(l: &str) -> Call {
    Call::GcodeRun(GcodeRunParams { line: l.into() })
}

pub(crate) fn run(c: &LocalClient, l: &str) -> Result<Vec<String>, ApiError> {
    let v = c.call(line(l))?;
    Ok(serde_json::from_value::<OutputResult>(v).unwrap().output)
}

/// Start the program afresh, now to begin as `start` says.
pub(crate) fn again(r: &Rig, c: &LocalClient, start: &str) {
    std::fs::write(r.dir.join("tune/start"), start).unwrap();
    restart(c).unwrap();
}

pub(crate) fn restart(c: &LocalClient) -> Result<Value, ApiError> {
    c.call(Call::ExtRestart(ExtRestartParams {
        plugin: "tune".into(),
    }))
}

/// The event log, each with its time.
pub(crate) fn log(c: &LocalClient) -> Vec<String> {
    let p = LogGetParams {
        after: None,
        limit: Some(1000),
    };
    let r: LogResult = serde_json::from_value(c.call(Call::LogGet(p)).unwrap()).unwrap();
    let e = r.events.iter();
    e.map(|e| format!("{:.6} {:?} {}", e.t_s, e.level, e.message))
        .collect()
}

pub(crate) fn logged(c: &LocalClient, what: &str) -> usize {
    log(c).iter().filter(|l| l.contains(what)).count()
}

/// At rest, ready, homed, and short of `end`.
fn stopped_before(c: &LocalClient, end: f64) {
    let d = c.state().unwrap();
    assert_eq!(d.summary, Summary::Idle, "{d:?}");
    let p: MotionPositionResult =
        serde_json::from_value(c.call(Call::MotionPosition).unwrap()).unwrap();
    let (q, l) = (p.queued.x.expect("homed"), p.live.x.expect("homed"));
    assert!((q - l).abs() < 0.05, "{p:?}");
    assert!(
        l > 10.0 && l < end - 1.0,
        "stopped at {l}, not before {end}"
    );
}

pub(crate) fn world() -> Clock {
    kiseki_time::World::new(1)
}

#[test]
fn a_program_serves_its_command() {
    let (r, c) = Rig::up(world(), "serve", "ok", plugin());
    let h = r.wait(&c, HostStatus::Ready);
    assert_eq!(
        (&h["restarts"], &h["last_error"]),
        (&json!(0), &Value::Null)
    );
    assert!(running(u32::try_from(h["pid"].as_u64().unwrap()).unwrap()));
    let m = r.daemon.as_ref().unwrap().handle().machine().unwrap();
    let before = m.motion_stats().runs;
    assert_eq!(run(&c, "TUNE N=120").unwrap(), ["120 moves"]);
    assert_eq!(m.motion_stats().runs - before, 1, "one continuous run");
    drop(m);
    // What it prints is in the log.
    assert_eq!(logged(&c, "plugin tune prints: up"), 1);
    assert_eq!(
        run(&c, "TUNE MODE=x").unwrap_err().message,
        "TUNE: no mode x"
    );
    // Its output lines do not fit a message: the command fails, not the host.
    let e = run(&c, "TUNE MODE=big").unwrap_err();
    assert!(e.message.contains("its output"), "{e:?}");
    // The console finds the plugin after a new session too.
    c.call(Call::SessionReconnect).unwrap();
    ready(&c);
    assert_eq!(run(&c, "TUNE").unwrap(), ["3 moves"]);
}

#[test]
fn a_program_relates_mscnt_to_the_position() {
    let (r, c) = Rig::up(world(), "driver", "ok", plugin());
    r.wait(&c, HostStatus::Ready);
    assert_eq!(
        run(&c, "TUNE MODE=driver").unwrap(),
        ["follows true, same true, homed true, refused true"]
    );
}

/// A plugin that follows the state alone finds a new epoch after every loss
/// of a motor's reference, one never seen before, also across a reconnect
/// and a reload that keeps its process. The event log of the run.
fn epochs(tag: &str, perturb: Option<u64>) -> Vec<String> {
    let (r, c) = Rig::up(kiseki_time::World::new(9), tag, "epochs", plugin());
    r.clock.world().unwrap().set_perturbation(perturb);
    let pid = r.wait(&c, HostStatus::Ready)["pid"].clone();
    // What the plugin has seen, `null` (no machine) left out.
    let seen = || -> Vec<u64> {
        r.clock.sleep(Duration::from_millis(600));
        let l = log(&c);
        l.iter()
            .filter_map(|l| l.split("epoch ").nth(1)?.parse().ok())
            .collect()
    };
    let machine = |call: Call| drop(c.call(call).unwrap());
    let home = || {
        machine(Call::MachineHome(HomeParams {
            axes: vec!["x".into()],
        }));
    };
    let same = seen();
    assert!(!same.is_empty());
    run(&c, "G1 X40 F6000").unwrap();
    assert_eq!(seen(), same, "a move is no loss");
    let mut top = *same.last().unwrap();
    let mut lost = |what: &str| {
        let s = seen();
        let now = *s.last().unwrap();
        assert!(now > top, "{what}: {now} after {top}: {s:?}");
        assert!(s.is_sorted_by(|a, b| a < b), "{what}: {s:?}");
        top = now;
    };
    home();
    lost("homed again");
    // Released and enabled within one look of the publisher: it cannot look
    // unchanged.
    drop(run(&c, "M84").unwrap());
    machine(Call::MachineEnable);
    lost("released and enabled");
    drop(run(&c, "M84").unwrap());
    lost("released");
    machine(Call::MachineEnable);
    home();
    lost("homed");
    machine(Call::SessionReconnect);
    lost("reconnected");
    // Back to where the first session was, count for count.
    machine(Call::MachineEnable);
    home();
    lost("homed after the reconnect");
    r.next.lock().unwrap().gcode_offset.max_change += 1.0;
    machine(Call::ConfigReload);
    lost("reloaded");
    machine(Call::MachineEnable);
    home();
    lost("homed after the reload");
    machine(Call::Estop);
    lost("stopped");
    machine(Call::MachineRecover);
    lost("recovered");
    machine(Call::SessionReconnect);
    lost("reconnected after a fault");
    assert_eq!(r.host(&c)["pid"], pid, "one process saw it all");
    log(&c)
}

#[test]
fn a_program_never_misses_a_lost_reference() {
    let a = epochs("epochs-a", None);
    assert_eq!(a, epochs("epochs-b", None), "same seed, same log");
    assert_eq!(a, epochs("epochs-c", Some(5)), "whatever the threads do");
}

#[test]
fn an_abort_cancels_the_command_in_the_program() {
    let (r, c) = Rig::up(world(), "abort", "ok", plugin());
    r.wait(&c, HostStatus::Ready);
    let id = c.send(line("TUNE MODE=endless"));
    r.clock.sleep(Duration::from_secs(5));
    // While it holds the machine it is not restarted.
    let e = restart(&c).unwrap_err();
    assert_eq!(e.code, ErrorCode::State);
    c.call(Call::MachineAbort).unwrap();
    let a = c.wait(Some(id), Duration::from_secs(60)).unwrap();
    assert_eq!(a.into_result().unwrap_err().code, ErrorCode::Cancelled);
    stopped_before(&c, 60.0);
    let l = log(&c).join("\n");
    let why = "aborted (machine.abort) / Err(Cancelled(\"aborted (machine.abort)\"))";
    assert!(l.contains(why), "{l}");
    // The same process serves the next.
    assert_eq!(run(&c, "TUNE").unwrap(), ["3 moves"]);
    assert_eq!(r.host(&c)["restarts"], 0);
}

/// It panics, exits, hangs, or leaves a program behind that holds its
/// connection, with motion queued: a planned stop, the machine ready, and
/// it is started again.
#[test]
fn a_program_that_ends_or_hangs_is_started_again() {
    let (r, c) = Rig::limited(world(), "crash", "ok", plugin(), HASTY);
    for (n, (mode, why)) in [
        ("panic", "exit status: 101"),
        ("exit", "exit status: 3"),
        ("hang", "did not yield within 1.5 s; signal: 9 (SIGKILL)"),
        ("orphan", "exit status: 0"),
    ]
    .into_iter()
    .enumerate()
    {
        let before = r.wait(&c, HostStatus::Ready);
        assert_eq!(before["restarts"], n);
        run(&c, "G1 X10 F6000").unwrap();
        let e = run(&c, &format!("TUNE N=100 MODE={mode}")).unwrap_err();
        assert_eq!(e.code, ErrorCode::Refused, "{mode}: {e:?}");
        if mode != "orphan" {
            stopped_before(&c, 110.0);
        }
        let h = r.host(&c);
        assert_eq!(h["state"], "restarting", "{mode}");
        let last = h["last_error"].as_str().unwrap();
        assert!(last.contains(why), "{mode}: {last}");
        assert!(!running(
            u32::try_from(before["pid"].as_u64().unwrap()).unwrap()
        ));
        let e = run(&c, "TUNE").unwrap_err();
        assert!(e.message.contains("is started again soon"), "{e:?}");
    }
    let l = log(&c);
    assert!(
        l.iter()
            .any(|l| l.contains("prints: the test asked for it"))
    );
    let child = l.iter().find_map(|l| l.split("prints: child ").nth(1));
    // `Rig`'s drop looks, and ends it if it is left.
    r.pids.lock().unwrap().push(child.unwrap().parse().unwrap());
}

/// One that ends at once is given up, after pauses that double; a restart
/// or a reload of the same config tries again.
#[test]
fn a_program_that_keeps_ending_is_given_up() {
    let (r, c) = Rig::up(world(), "giveup", "exit", plugin());
    let h = r.wait(&c, HostStatus::Failed);
    assert_eq!(h["restarts"], CRASH_LIMIT - 1);
    assert_eq!(h["pid"], Value::Null);
    let l = log(&c);
    let at: Vec<f64> = l
        .iter()
        .filter(|l| l.contains("exit status: 4"))
        .map(|l| l.split(' ').next().unwrap().parse().unwrap())
        .collect();
    let pauses: Vec<f64> = at.windows(2).map(|w| (w[1] - w[0]).round()).collect();
    assert_eq!(pauses, [1.0, 2.0, 4.0, 8.0], "{l:?}");
    assert!(l.iter().any(|l| l.contains("given up after 5 times")));
    r.clock.sleep(Duration::from_secs(100));
    assert_eq!(logged(&c, "exit status: 4"), CRASH_LIMIT);
    let e = run(&c, "TUNE").unwrap_err();
    assert!(e.message.contains("exit status: 4"), "{e:?}");
    restart(&c).unwrap();
    r.wait(&c, HostStatus::Restarting);
    r.wait(&c, HostStatus::Failed);
    assert_eq!(logged(&c, "exit status: 4"), 2 * CRASH_LIMIT);
    c.call(Call::ConfigReload).unwrap();
    r.wait(&c, HostStatus::Restarting);
}

/// A reload starts, restarts and stops hosts as the config says, and a
/// restart on request is not a crash.
#[test]
fn hosts_follow_the_config() {
    let (r, c) = Rig::up(world(), "reload", "none", plugin());
    assert_eq!(r.host(&c), Value::Null);
    let reload = |start: &str| {
        *r.next.lock().unwrap() = config(&r.dir, start, plugin());
        c.call(Call::ConfigReload).unwrap();
        ready(&c);
    };
    reload("ok");
    let a = r.wait(&c, HostStatus::Ready);
    reload("motion");
    let b = r.wait(&c, HostStatus::Ready);
    assert_ne!(a["pid"], b["pid"]);
    assert!(!running(u32::try_from(a["pid"].as_u64().unwrap()).unwrap()));
    // The machine is homed now: its own session, outside a command, moves.
    restart(&c).unwrap();
    r.clock.sleep(Duration::from_secs(5));
    let d = r.wait(&c, HostStatus::Ready);
    assert_ne!(b["pid"], d["pid"]);
    assert_eq!(
        logged(&c, "plugin tune: moved to 20.0"),
        2,
        "{:#?}",
        log(&c)
    );
    assert_eq!(logged(&c, "a restart was asked for"), 1, "{:#?}", log(&c));
    reload("none");
    assert_eq!(r.host(&c), Value::Null);
    assert!(!running(u32::try_from(d["pid"].as_u64().unwrap()).unwrap()));
    assert_eq!(restart(&c).unwrap_err().code, ErrorCode::Refused);
}

/// What cannot be started is said where a person looks.
#[test]
fn a_program_that_is_missing_or_not_supported() {
    let file = std::env::temp_dir().join(format!("kiseki-host-noexec-{}", std::process::id()));
    std::fs::write(&file, "no program").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    for (tag, program, why) in [
        ("missing", Path::new("/nonexistent"), "No such file"),
        ("plain", file.as_path(), "Permission denied"),
    ] {
        let (r, c) = Rig::up(world(), tag, "ok", program);
        let h = r.wait(&c, HostStatus::Failed);
        let last = h["last_error"].as_str().unwrap();
        assert!(last.contains("bin/tune") && last.contains(why), "{last}");
        // Put in place, it runs.
        *r.next.lock().unwrap() = config(&r.dir, "ok", plugin());
        restart(&c).unwrap();
        r.wait(&c, HostStatus::Ready);
        assert_eq!(run(&c, "TUNE").unwrap(), ["3 moves"]);
    }
    let _ = std::fs::remove_file(&file);
    let dir = std::env::temp_dir().join(format!("kiseki-host-python-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("gcode")).unwrap();
    std::fs::create_dir_all(dir.join("tune")).unwrap();
    std::fs::write(
        dir.join("tune/plugin.kdl"),
        "plugin \"tune\" version=\"1\" api=0 license=\"MPL-2.0\"\nextension python=\"tune\"\ncommand \"TUNE\"\n",
    )
    .unwrap();
    let cfg = load(&dir, "plugin \"tune\" path=\"tune\"\n");
    let (r, c) = Rig::with(world(), dir, cfg, HostLimits::default());
    r.wait(&c, HostStatus::Failed);
    let e = run(&c, "TUNE").unwrap_err();
    assert!(e.message.contains("not supported yet"), "{e:?}");
}

/// The daemon ends while a command runs, while a program is stuck and while
/// one ignores the end of its connection: no process outlives it (`Rig`'s
/// drop looks).
#[test]
fn a_shutdown_leaves_no_process() {
    let (r, c) = Rig::up(world(), "stop", "ok", plugin());
    r.wait(&c, HostStatus::Ready);
    let _ = c.send(line("TUNE MODE=endless"));
    r.clock.sleep(Duration::from_secs(3));
    drop(r);
    // Never yields after its hello.
    let (r, c) = Rig::limited(world(), "stuck", "ok", plugin(), HASTY);
    r.wait(&c, HostStatus::Ready);
    again(&r, &c, "stuck");
    r.wait(&c, HostStatus::Restarting);
    let killed = logged(&c, "did not yield within 1.5 s; signal: 9 (SIGKILL)");
    assert_eq!(killed, 1);
    drop(r);
    let (r, c) = Rig::up(world(), "deaf", "ok", plugin());
    r.wait(&c, HostStatus::Ready);
    again(&r, &c, "deaf");
    r.wait(&c, HostStatus::Ready);
}

/// A program that does not go when its connection closes gets SIGTERM, and
/// one that ignores that too SIGKILL.
#[test]
fn a_deaf_program_is_ended_step_by_step() {
    let (r, c) = Rig::up(world(), "steps", "ok", plugin());
    r.wait(&c, HostStatus::Ready);
    again(&r, &c, "deaf");
    r.wait(&c, HostStatus::Ready);
    // A signal that a shell ignores is ignored by what it becomes.
    let sh = r.dir.join("tune/bin/sh");
    let text = format!("#!/bin/sh\ntrap '' TERM\nexec '{}'\n", plugin().display());
    std::fs::write(&sh, text).unwrap();
    std::fs::set_permissions(&sh, std::fs::Permissions::from_mode(0o755)).unwrap();
    config(&r.dir, "ok", &sh);
    restart(&c).unwrap();
    r.clock.sleep(Duration::from_secs(1));
    r.wait(&c, HostStatus::Ready);
    restart(&c).unwrap();
    r.clock.sleep(Duration::from_secs(1));
    r.wait(&c, HostStatus::Ready);
    let l = log(&c);
    let ends: Vec<&str> = l
        .iter()
        .filter_map(|l| l.split("a restart was asked for; ").nth(1))
        .collect();
    assert_eq!(
        ends,
        [
            "exit status: 0",
            "signal: 15 (SIGTERM)",
            "signal: 9 (SIGKILL)"
        ],
        "{l:#?}"
    );
}

/// The connection is one plugin's: its program cannot be another's host.
#[test]
fn a_program_that_names_another_plugin_is_refused() {
    let dir = std::env::temp_dir().join(format!("kiseki-host-other-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let other = dir.join("other");
    let _ = std::fs::remove_file(&other);
    // Its name tells it.
    std::fs::write(
        &other,
        format!("#!/bin/bash\nexec -a other '{}'\n", plugin().display()),
    )
    .unwrap();
    std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (r, c) = Rig::up(world(), "name", "ok", &other);
    let h = r.wait(&c, HostStatus::Failed);
    let last = h["last_error"].as_str().unwrap();
    assert!(
        last.contains("it is the host of `tune`, not `other`"),
        "{last}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A program that prints a lot does not fill the event log, nor does it
/// block on a full pipe.
#[test]
fn a_flood_of_output_is_cut() {
    let (r, c) = Rig::up(world(), "flood", "ok", plugin());
    r.wait(&c, HostStatus::Ready);
    run(&c, "TUNE MODE=print N=1000").unwrap();
    r.clock.sleep(Duration::from_secs(1));
    let n = logged(&c, "prints: ");
    assert!((50..=110).contains(&n), "{n}");
    assert_eq!(logged(&c, "lines are dropped"), 1, "{:#?}", log(&c));
    assert_eq!(run(&c, "TUNE").unwrap(), ["3 moves"]);
}

/// So is one that makes entries itself, on the same budget.
#[test]
fn a_flood_of_log_entries_is_cut() {
    let (r, c) = Rig::up(world(), "entries", "ok", plugin());
    r.wait(&c, HostStatus::Ready);
    run(&c, "TUNE MODE=log N=1000").unwrap();
    let n = logged(&c, "plugin tune: entry");
    assert!((50..=100).contains(&n), "{n}");
    assert_eq!(logged(&c, "lines are dropped"), 1);
    // About one per second from here on.
    r.clock.sleep(Duration::from_secs(60));
    run(&c, "TUNE MODE=log N=1000").unwrap();
    let more = logged(&c, "plugin tune: entry") - n;
    assert!((50..=65).contains(&more), "{more}");
}

/// The time `f` takes on the daemon's clock.
fn took(r: &Rig, f: impl FnOnce()) -> f64 {
    let t0 = r.clock.now();
    f();
    r.clock.elapsed(t0).as_secs_f64()
}

/// What a plugin asks of the command queue while its own command runs would
/// wait for that command: refused at once, also in a job, and the command
/// goes on.
#[test]
fn a_command_that_waits_for_itself_is_refused() {
    let (r, c) = Rig::up(world(), "nested", "ok", plugin());
    r.wait(&c, HostStatus::Ready);
    let refused = |n: usize| {
        for m in ["gcode.run", "session.open", "machine.enable"] {
            assert_eq!(
                logged(&c, &format!("nested {m}: Busy")),
                n,
                "{:#?}",
                log(&c)
            );
        }
    };
    let t = took(&r, || {
        assert_eq!(run(&c, "TUNE MODE=nested").unwrap(), ["nested"]);
    });
    assert!(t < 5.0, "{t} s");
    refused(1);
    let t = took(&r, || {
        c.call(Call::JobStart(JobStartParams {
            file: String::new(),
            run: Some("TUNE MODE=nested".into()),
        }))
        .unwrap();
        idle(&c);
    });
    assert!(t < 10.0, "{t} s");
    refused(2);
    let d = c.state().unwrap();
    let last = serde_json::to_value(&d).unwrap()["last_job"].to_string();
    assert!(last.contains("done") || last.contains("complete"), "{last}");
}

/// What a plugin had queued when its own command came first is given back:
/// the command runs, and the plugin tries again.
#[test]
fn what_waits_behind_the_plugins_own_command_is_given_back() {
    for start in ["late", "late-line"] {
        let (r, c) = Rig::up(world(), start, "ok", plugin());
        r.wait(&c, HostStatus::Ready);
        again(&r, &c, start);
        r.wait(&c, HostStatus::Ready);
        let long = c.send(line("G4 P9000"));
        let tune = c.send(line("TUNE"));
        let t = took(&r, || {
            let a = c.wait(Some(tune), Duration::from_secs(400)).unwrap();
            a.into_result().unwrap();
        });
        assert!(t < 15.0, "{start}: {t} s");
        assert!(c.answered(long));
        r.clock.sleep(Duration::from_secs(2));
        let l = log(&c);
        let busy = l.iter().position(|l| {
            l.contains("install: Err(Api(") && l.contains("this plugin's session began first")
        });
        let ok = l.iter().position(|l| l.contains("install: Ok(())"));
        assert!(busy.is_some() && busy < ok, "{start}: {l:#?}");
    }
    // A line of its own that calls its own command.
    let (r, c) = Rig::up(world(), "self", "ok", plugin());
    again(&r, &c, "self");
    r.clock.sleep(Duration::from_secs(1));
    assert_eq!(logged(&c, "waits for this very call"), 1, "{:#?}", log(&c));
    assert_eq!(run(&c, "TUNE").unwrap(), ["3 moves"]);
}

/// A session of the plugin's own that is aborted, in a sleep or in a move,
/// or that ends with an error, is over: the next one opens.
#[test]
fn a_plugins_own_session_is_over_however_it_ends() {
    let (r, c) = Rig::up(world(), "own", "ok", plugin());
    r.wait(&c, HostStatus::Ready);
    again(&r, &c, "own");
    for n in 1..=2 {
        for _ in 0..100 {
            if logged(&c, "opened by client") == n {
                break;
            }
            r.clock.sleep(Duration::from_millis(200));
        }
        r.clock.sleep(Duration::from_secs(9));
        c.call(Call::MachineAbort).unwrap();
    }
    r.clock.sleep(Duration::from_secs(10));
    let l = log(&c);
    let own: Vec<&str> = l
        .iter()
        .filter_map(|l| l.split("plugin tune: own: ").nth(1))
        .collect();
    assert_eq!(
        (own.len(), &own[2..]),
        (4, &["true", "Ok(())"][..]),
        "{l:#?}"
    );
    assert!(
        own[..2].iter().all(|o| o.starts_with("Err(Cancelled(")),
        "{l:#?}"
    );
    assert_eq!(run(&c, "TUNE").unwrap(), ["3 moves"]);
}

/// A session opened by hand and forgotten is closed once the plugin waits
/// for commands.
#[test]
fn a_session_left_open_is_closed() {
    let (r, c) = Rig::up(world(), "leak", "ok", plugin());
    r.wait(&c, HostStatus::Ready);
    again(&r, &c, "leak");
    r.clock.sleep(Duration::from_secs(1));
    let t = took(&r, || {
        run(&c, "G1 X30").unwrap();
    });
    assert!(t < 5.0, "{t} s: {:#?}", log(&c));
    assert_eq!(logged(&c, "plugin tune: leaked"), 1);
    assert_eq!(logged(&c, "was left open; it is closed now"), 1);
}

/// A plugin that serves commands and does something again after every
/// homing.
#[test]
fn a_plugin_installs_again_after_a_homing() {
    let (r, c) = Rig::up(world(), "install", "installer", plugin());
    r.wait(&c, HostStatus::Ready);
    let installs = |n: usize| {
        r.clock.sleep(Duration::from_secs(1));
        assert_eq!(logged(&c, "install: Ok(())"), n, "{:#?}", log(&c));
        assert_eq!(run(&c, "TUNE").unwrap(), ["3 moves"]);
    };
    installs(1);
    c.call(Call::MachineDisable).unwrap();
    installs_not(&r, &c);
    ready(&c);
    installs(2);
}

fn installs_not(r: &Rig, c: &LocalClient) {
    r.clock.sleep(Duration::from_secs(1));
    assert_eq!(logged(c, "install: Ok(())"), 1);
    assert_eq!(run(c, "TUNE N=0").unwrap(), ["0 moves"]);
}

/// In virtual time too, a host that is killed while it waits is noticed.
#[test]
fn a_host_killed_while_it_waits_is_started_again() {
    let (r, c) = Rig::up(world(), "killed", "ok", plugin());
    let h = r.wait(&c, HostStatus::Ready);
    kill(u32::try_from(h["pid"].as_u64().unwrap()).unwrap());
    r.clock.sleep(Duration::from_secs(5));
    let after = r.wait(&c, HostStatus::Ready);
    assert_ne!(h["pid"], after["pid"]);
    assert_eq!(after["restarts"], 1);
    assert_eq!(logged(&c, "it exited; signal: 9 (SIGKILL)"), 1);
}

/// Every event with its time, the output and the end time of a run that
/// moves, sleeps, prints, follows the state, and crashes.
fn story(tag: &str, perturb: Option<u64>) -> Vec<String> {
    let (r, c) = Rig::up(kiseki_time::World::new(7), tag, "ok", plugin());
    r.clock.world().unwrap().set_perturbation(perturb);
    r.wait(&c, HostStatus::Ready);
    let mut v = run(&c, "TUNE MODE=story N=12").unwrap();
    v.push(run(&c, "TUNE MODE=exit N=40").unwrap_err().message);
    r.wait(&c, HostStatus::Ready);
    v.extend(run(&c, "TUNE MODE=story N=3").unwrap());
    v.extend(log(&c));
    v.push(r.clock.world().unwrap().now_ns().to_string());
    v
}

#[test]
fn the_same_seed_gives_the_same_log_with_a_process() {
    let a = story("story-a", None);
    assert!(a[0].starts_with("true "), "{a:?}");
    assert!(a.iter().any(|l| l.contains("prints: line 11")), "{a:?}");
    assert_eq!(a, story("story-b", None));
    // Whatever the real speed of the threads.
    assert_eq!(a, story("story-c", Some(5)));
}

/// On a real clock: a host that sleeps in the machine's time is not hung, a
/// hung one is killed and started again, and it inherits nothing of the
/// daemon's but its three descriptors.
#[test]
fn a_program_on_a_real_clock() {
    let (r, c) = Rig::limited(Clock::real(), "real", "ok", plugin(), HASTY);
    let h = r.wait(&c, HostStatus::Ready);
    let pid = h["pid"].as_u64().unwrap();
    let fds: Vec<String> = std::fs::read_dir(format!("/proc/{pid}/fd"))
        .unwrap()
        .map(|f| f.unwrap().path())
        .map(|f| std::fs::read_link(f).unwrap().display().to_string())
        .collect();
    let of = |k: &str| fds.iter().filter(|f| f.starts_with(k)).count();
    // Its input and the client crate's two copies of it; its output.
    assert_eq!(
        (of("socket:"), of("pipe:"), fds.len()),
        (3, 2, 5),
        "{fds:?}"
    );
    let long = Duration::from_secs(60);
    let out = c.call_within(line("TUNE MODE=sleep"), long).unwrap();
    assert_eq!(out["output"][0], "slept");
    let e = c.call_within(line("TUNE N=0 MODE=hang"), long).unwrap_err();
    assert!(e.message.contains("did not yield within 1.5 s"), "{e:?}");
    let h = r.wait(&c, HostStatus::Ready);
    assert_eq!(h["restarts"], 1);
    assert_ne!(h["pid"], pid);
    let e = c.call_within(line("TUNE N=0 MODE=exit"), long).unwrap_err();
    assert!(e.message.contains("exited"), "{e:?}");
    r.wait(&c, HostStatus::Ready);
    // Shut down while it is stuck: it does not go by itself.
    let _ = c.send(line("TUNE N=0 MODE=hang"));
    r.clock.sleep(Duration::from_millis(200));
}

/// A command that arrives while the host works outside a session waits for
/// it: the shorter limit of a session is not for work begun before it.
#[test]
fn a_host_at_work_when_a_command_arrives_is_not_hung() {
    let (r, c) = Rig::limited(Clock::real(), "busy", "busy", plugin(), HASTY);
    r.wait(&c, HostStatus::Ready);
    let before = logged(&c, "computing");
    for _ in 0..1000 {
        if logged(&c, "computing") > before {
            break;
        }
        r.clock.sleep(Duration::from_millis(5));
    }
    // It works 3 s at a time, a session allows 1.5 s.
    r.clock.sleep(Duration::from_millis(100));
    let out = c
        .call_within(line("TUNE N=0"), Duration::from_secs(20))
        .unwrap();
    assert_eq!(out["output"][0], "0 moves");
    assert_eq!(r.host(&c)["restarts"], 0);
    let l = log(&c);
    let busy = "Warn plugin tune is still busy with something else: its command has waited 1.5 s";
    assert_eq!(l.iter().filter(|e| e.contains(busy)).count(), 1, "{l:#?}");
}

/// A job cancelled while its command waits for a host that is starting ends
/// as any other cancelled job.
#[test]
fn a_job_cancelled_while_its_plugin_starts_is_cancelled() {
    let (r, c) = Rig::up(Clock::real(), "jobslow", "ok", plugin());
    r.wait(&c, HostStatus::Ready);
    // On a real clock the clock model may need a moment.
    for _ in 0..20 {
        if c.call(Call::MachineEnable).is_ok() {
            break;
        }
        r.clock.sleep(Duration::from_millis(500));
    }
    std::fs::write(r.dir.join("gcode/own.gcode"), "G4 P10\nTUNE N=0\n").unwrap();
    again(&r, &c, "slow");
    c.call(Call::JobStart(JobStartParams {
        file: "own.gcode".into(),
        run: None,
    }))
    .unwrap();
    r.clock.sleep(Duration::from_millis(300));
    c.call(Call::JobCancel).unwrap();
    let d = c
        .wait_state(Duration::from_secs(20), |d| d.last_job.is_some())
        .unwrap();
    let last = &d.last_job.as_ref().unwrap().status;
    assert_eq!(last.state, "cancelled", "{last:?} {:#?}", log(&c));
    assert!(logged(&c, "0 moves") == 0);
}

/// A command waits for a host that is starting, and an abort ends that wait.
#[test]
fn a_command_waits_for_a_host_that_starts() {
    let (r, c) = Rig::up(Clock::real(), "slow", "ok", plugin());
    r.wait(&c, HostStatus::Ready);
    let long = Duration::from_secs(20);
    again(&r, &c, "slow");
    let out = c.call_within(line("TUNE N=0"), long).unwrap();
    assert_eq!(out["output"][0], "0 moves");
    restart(&c).unwrap();
    let id = c.send(line("TUNE N=0"));
    r.clock.sleep(Duration::from_millis(300));
    let t0 = r.clock.now();
    c.call(Call::MachineAbort).unwrap();
    let a = c.wait(Some(id), long).unwrap();
    assert_eq!(a.into_result().unwrap_err().code, ErrorCode::Cancelled);
    let t = r.clock.elapsed(t0);
    assert!(t < Duration::from_millis(900), "{t:?}");
}
