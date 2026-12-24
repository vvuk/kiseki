// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Sample streams, the print times of moves, and what a plugin keeps: the
//! daemon in virtual time with a real plugin process
//! (`test-plugin/record.rs`), the simulated ADXL345 and the mechanical
//! plant it sits on.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::host_process::{idle, line, log, logged, plugin, ready, restart, run};
use kiseki_api::ext::{
    HISTORY_MAX, MotionHistoryParams, MotionMovesParams, MotionMovesResult, MoveTimes,
    StreamOpenParams,
};
use kiseki_api::{Call, ErrorCode, Summary};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_machine::{MotorOffset, OffsetBounds, OffsetControl};
use kiseki_printer::{
    Daemon, DaemonOptions, HostIo, HostLimits, HostMessage, LocalClient, SocketIo,
};
use kiseki_time::Clock;
use serde_json::Value;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::TryRecvError;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MANIFEST: &str = r#"plugin "tune" version="1.0" api=0 license="MPL-2.0"
extension exec="bin/tune"
needs "motion" "stream:accel" "excite" "driver-registers" "files"
command "REC" { param "MODE" type="string" default="sweep"; }
command "BESIDE" during-job=#true { param "MODE" type="string" default="keep"; }
object {
    field "best" type="number"
    field "note" type="string"
}
option "start" type="string" default="ok"
"#;

struct Rig {
    clock: Clock,
    daemon: Option<Daemon>,
    dir: PathBuf,
    /// What a `config.reload` loads.
    next: Arc<Mutex<PrinterConfig>>,
}

impl Rig {
    fn up(seed: u64, tag: &str, extra: &str) -> (Rig, LocalClient) {
        Self::with(seed, tag, extra, MANIFEST)
    }

    fn with(seed: u64, tag: &str, extra: &str, manifest: &str) -> (Rig, LocalClient) {
        let (r, c) = Self::start(
            kiseki_time::World::new(seed),
            tag,
            extra,
            manifest,
            Some(HostLimits::default()),
        );
        ready(&c);
        (r, c)
    }

    /// `run`: the daemon starts the program.
    fn start(
        clock: Clock,
        tag: &str,
        extra: &str,
        manifest: &str,
        run: Option<HostLimits>,
    ) -> (Rig, LocalClient) {
        let dir = std::env::temp_dir().join(format!("kiseki-stream-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("gcode")).unwrap();
        std::fs::create_dir_all(dir.join("tune/bin")).unwrap();
        std::os::unix::fs::symlink(plugin(), dir.join("tune/bin/tune")).unwrap();
        std::fs::write(dir.join("tune/plugin.kdl"), manifest).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        std::fs::write(
            dir.join("top.kdl"),
            format!(
                "format-version 1\ninclude \"corexy-accel-ebb36.kdl\"\nplugin \"tune\" path=\"tune\"\n{extra}"
            ),
        )
        .unwrap();
        let cfg = PrinterConfig::load(
            dir.join("top.kdl"),
            &LoadOptions {
                board_dirs: vec![root.join("configs/boards"), root.join("configs/sim")],
                include_dirs: vec![root.join("configs/sim")],
                ..Default::default()
            },
        )
        .unwrap();
        let cfg = kiseki_machine::sim::with_model_calibration(cfg);
        let next = Arc::new(Mutex::new(cfg.clone()));
        let (source, _) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        });
        let mut opts = DaemonOptions::new("host", Ok(cfg), source, dir.join("gcode"));
        opts.run_plugins = run;
        let n = next.clone();
        opts.reload = Some(Box::new(move || Ok(n.lock().unwrap().clone())));
        opts.plugin_data = Some(dir.join("plugins"));
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        let r = Rig {
            clock,
            daemon: Some(daemon),
            dir,
            next,
        };
        let c = r.client();
        idle(&c);
        (r, c)
    }

    fn client(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(d) = self.daemon.take() {
            d.shutdown();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Run `REC`; its output as lines.
fn rec(c: &LocalClient, mode: &str) -> Result<Vec<String>, kiseki_api::ApiError> {
    let out = run(c, &format!("REC MODE={mode}"))?;
    Ok(out
        .iter()
        .flat_map(|l| l.lines())
        .map(String::from)
        .collect())
}

/// The numbers of an output line, its first word left out.
fn numbers(l: &str) -> Vec<f64> {
    l.split(' ').filter_map(|w| w.parse().ok()).collect()
}

fn sweep(tag: &str, perturb: Option<u64>) -> Vec<String> {
    let (r, c) = Rig::up(5, tag, "");
    r.clock.world().unwrap().set_perturbation(perturb);
    rec(&c, "sweep").unwrap()
}

/// A shake between two lines is found in the recording at its own frequency
/// and between its own print times, not in the lines beside it.
#[test]
fn a_recording_is_cut_by_the_moves() {
    let out = sweep("sweep", None);
    let n: Vec<Vec<f64>> = out.iter().map(|l| numbers(l)).collect();
    let (before, during, after) = (n[1][0], n[2][0], n[3][0]);
    assert!(n[0][0] > 5.0 && n[0][0] < 100.0, "{out:?}");
    assert!(during > 0.1, "{out:?}");
    assert!(during > 20.0 * before && during > 20.0 * after, "{out:?}");
    // 50 mm at 50 mm/s, less the ramps, at 1600 Hz or so.
    for (i, k) in [(1, 4), (3, 5)] {
        assert!(n[k][0] > 0.8 && n[k][0] < 1.0, "{out:?}");
        assert!((n[k][1] - 50.0).abs() < 1e-6, "{out:?}");
        assert!((n[i][1] / n[k][0] / 1600.0 - 1.0).abs() < 0.1, "{out:?}");
    }
    let close: Value = serde_json::from_str(&out[6]).unwrap();
    assert_eq!(close["ended"], Value::Null, "{close}");
    for k in ["dropped_batches", "gaps", "lost", "overflows"] {
        assert_eq!(close[k], 0, "{close}");
    }
    // The bound; `accel_live` of kiseki-machine holds the times against it.
    let align = close["align_ms"].as_f64().unwrap();
    assert!(align > 0.0 && align < 1.0, "{close}");
}

#[test]
fn a_recording_repeats() {
    let a = sweep("repeat", None);
    assert_eq!(a, sweep("repeat", None));
    assert_eq!(a, sweep("repeat", Some(3)));
}

/// The sensor feels the acceleration between the print times of the ramps,
/// on the whole; how well a single sample's time is right is tested in
/// `accel_live` of kiseki-machine.
#[test]
fn the_ramps_are_between_their_print_times() {
    let (_r, c) = Rig::up(6, "edges", "");
    let out = rec(&c, "edges").unwrap();
    let n = numbers(&out[0]);
    assert!(n[0].abs() < 0.03 && n[2].abs() < 0.03, "{out:?}");
    assert!(n[1].abs() > 0.1 && n[3].abs() > 0.1, "{out:?}");
    assert!(n[1] * n[3] < 0.0, "{out:?}");
}

/// The history of the motion, for a plugin: on the clock of `move_times`,
/// more times than one call takes, waiting for those to come.
#[test]
fn the_history_agrees_with_the_moves_times() {
    let (_r, c) = Rig::up(12, "history", "");
    let out = rec(&c, "history").unwrap();
    // A motor stands still between two samples, 0.1 ms.
    let n = numbers(&out[0]);
    assert!(n[0] < 50.0 * 1.5e-4 && n[1] < 1.5e-4, "{out:?}");
    let n = numbers(&out[1]);
    assert!(n[0] == 1502.0 && n[1] >= 0.5 && n[1] < 1.0, "{out:?}");
    assert!(out[2].contains("position: [Some(60.0"), "{out:?}");
    assert_eq!(out[3], "[Missing { missing: Old }]");
    let ask = |n: usize| {
        let times = vec![1.0; n];
        c.call(Call::MotionHistory(MotionHistoryParams { times }))
    };
    assert!(ask(HISTORY_MAX).is_ok());
    let e = ask(HISTORY_MAX + 1).unwrap_err();
    assert!(e.message.contains("at most 1024"), "{e:?}");
}

#[test]
fn what_a_stream_refuses() {
    let (_r, c) = Rig::up(7, "refused", "");
    let out = rec(&c, "refused").unwrap();
    let get = |k: &str| {
        let l = out.iter().find_map(|l| l.strip_prefix(&format!("{k}: ")));
        l.unwrap_or_else(|| panic!("{k}: {out:?}")).to_string()
    };
    for ok in ["G4 P10", "G1 X31", "M400", "home after"] {
        assert_eq!(get(ok), "ok", "{ok}");
    }
    for (what, why) in [
        ("open moving", "motion is queued"),
        ("open other", "only `accelerometers.<name>`"),
        ("open twice", "is open; close it first"),
        ("home", "accelerometer stream is open"),
        ("G28", "accelerometer stream is open"),
        ("register", ""),
        ("measure", ""),
        ("close none", "stream 99 is not open"),
    ] {
        let e = get(what);
        assert!(e != "ok" && e.contains(why), "{what}: {e}");
    }
    for probe in ["PROBE", "BED_MESH_CALIBRATE"] {
        assert_ne!(get(probe), "ok");
    }
    assert_eq!(rec(&c, "burst").unwrap(), ["in order"]);
}

#[test]
fn a_stream_ends_at_its_limit_and_with_its_session() {
    let (_r, c) = Rig::up(8, "limit", "");
    let out = rec(&c, "limit").unwrap();
    let n = numbers(&out[0]);
    assert!((n[0] - 3.0).abs() < 0.1 && n[1] == 0.0, "{out:?}");
    assert!(out[0].contains("its time limit"), "{out:?}");
    assert_eq!(rec(&c, "leave").unwrap(), ["left"]);
    // Nothing is refused any more.
    run(&c, "G28 X").unwrap();
    assert_eq!(rec(&c, "leave").unwrap(), ["left"]);
}

fn answer(c: &LocalClient, id: u64) -> Result<Value, kiseki_api::ApiError> {
    let r = c.wait(Some(id), Duration::from_secs(120));
    r.expect("an answer").into_result()
}

fn times(c: &LocalClient, moves: &[u64]) -> Vec<Option<MoveTimes>> {
    let p = MotionMovesParams {
        moves: moves.to_vec(),
    };
    let r = c.call(Call::MotionMoves(p)).unwrap();
    serde_json::from_value::<MotionMovesResult>(r)
        .unwrap()
        .moves
}

/// An abort: the move under way is finished, the one behind it is not, and
/// the handles say so. The other client's move waits, then runs.
#[test]
fn an_abort_ends_the_stream_and_says_what_ran() {
    let (r, c) = Rig::up(9, "abort", "");
    let running = c.send(line("REC MODE=long"));
    let other = r.client();
    let mv = other.send(line("G1 X50 F6000"));
    for _ in 0..100 {
        if logged(&c, "moves Some(") > 0 {
            break;
        }
        r.clock.sleep(Duration::from_millis(100));
    }
    // Whatever reaches the machine beside the session's thread is refused.
    let m = r.daemon.as_ref().unwrap().handle().machine().unwrap();
    let e = m.queue_move([Some(50.0), None, None], None, 50.0);
    assert!(e.unwrap_err().to_string().contains("stream is open"));
    drop(m);
    c.call(Call::MachineAbort).unwrap();
    let e = answer(&c, running).unwrap_err();
    assert!(e.message.contains("abort"), "{e:?}");
    answer(&other, mv).unwrap();
    let l = log(&c);
    let l = l.iter().find(|l| l.contains("moves Some(")).unwrap();
    let ids: Vec<u64> = l
        .split("Some(")
        .skip(1)
        .map(|s| s.split(')').next().unwrap().parse().unwrap())
        .collect();
    let t = times(&c, &ids);
    let (first, second) = (t[0].as_ref().unwrap(), t[1].as_ref().unwrap());
    assert!(first.start.is_some() && first.end > first.start, "{t:?}");
    assert!(second.cut_short, "{t:?}");
    let e = c
        .call(Call::MotionMoves(MotionMovesParams {
            moves: vec![u64::MAX],
        }))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused);
    run(&c, "G28 X").unwrap();
}

/// An emergency stop in the middle of a move: its times end there.
#[test]
fn an_estop_cuts_a_move_short() {
    let (r, c) = Rig::up(10, "estop", "");
    let running = c.send(line("REC MODE=long"));
    r.clock.sleep(Duration::from_secs(6));
    c.call(Call::Estop).unwrap();
    assert!(answer(&c, running).is_err());
    let now = c.state().unwrap().t_s;
    let l = log(&c);
    let l = l.iter().find(|l| l.contains("moves Some(")).unwrap();
    let id = l.split("Some(").nth(1).unwrap().split(')').next().unwrap();
    let t = times(&c, &[id.parse().unwrap()])[0].clone().unwrap();
    assert!(t.cut_short && t.end.unwrap() <= now + 0.5, "{t:?} {now}");
    assert!(t.cruise.as_ref().unwrap().end <= t.end.unwrap(), "{t:?}");
}

/// The program dies with a stream open: the motion ends, the sensor is free
/// and the next program can record.
#[test]
fn a_program_that_dies_leaves_no_stream() {
    let (r, c) = Rig::up(11, "die", "");
    let e = rec(&c, "die").unwrap_err();
    assert!(e.message.contains("exited"), "{e:?}");
    run(&c, "G28 X").unwrap();
    r.clock.sleep(Duration::from_secs(3));
    assert_eq!(rec(&c, "leave").unwrap(), ["left"]);
}

/// Not without the word in the manifest, not in a print, and only for a
/// plugin.
#[test]
fn who_may_open_a_stream() {
    let plain = MANIFEST
        .replace(" \"stream:accel\"", "")
        .replace(" \"files\"", "");
    let (_r, c) = Rig::with(12, "needs", "", &plain);
    let e = rec(&c, "leave").unwrap_err();
    assert!(e.message.contains("needs \"stream:accel\""), "{e:?}");
    let e = rec(&c, "dir").unwrap_err();
    assert!(e.message.contains("needs \"files\""), "{e:?}");
    let open = || {
        Call::StreamOpen(StreamOpenParams {
            source: "accelerometers.toolhead".into(),
            ..Default::default()
        })
    };
    assert_eq!(c.call(open()).unwrap_err().code, ErrorCode::State);
    c.call(Call::SessionOpen).unwrap();
    assert_eq!(c.call(open()).unwrap_err().code, ErrorCode::Forbidden);

    let (r, c) = Rig::up(13, "job", "");
    std::fs::write(r.dir.join("gcode/a.gcode"), "G28\nREC MODE=leave\n").unwrap();
    let p = serde_json::from_value(serde_json::json!({"file": "a.gcode"})).unwrap();
    c.call(Call::JobStart(p)).unwrap();
    c.wait_state(Duration::from_secs(120), |d| d.summary == Summary::Idle)
        .unwrap();
    assert!(
        logged(&c, "stream.open: not while printing") > 0,
        "{:?}",
        log(&c)
    );
}

/// Typed values that macros read, gone with the program; files that stay.
#[test]
fn what_a_plugin_keeps() {
    let (r, c) = Rig::up(
        14,
        "keep",
        "gcode-macro \"BEST\" {\n    gcode \"ECHO best {printer.ext.tune.best}\"\n}\n",
    );
    let best = || {
        r.clock.sleep(Duration::from_millis(600));
        let p = kiseki_api::objects::ObjectsGetParams {
            select: [("ext.tune".to_string(), Some(vec!["best".to_string()]))].into(),
        };
        c.call(Call::ObjectsGet(p)).unwrap()["objects"]["ext.tune"]["best"].clone()
    };
    assert_eq!(best(), Value::Null);
    assert!(run(&c, "BEST").is_err());
    assert_eq!(rec(&c, "set").unwrap(), ["ok"]);
    assert_eq!(best(), 41.5);
    assert_eq!(run(&c, "BEST").unwrap(), ["best 41.5"]);
    let bad = rec(&c, "set-bad").unwrap();
    assert!(bad[0].contains("`best` is a number"), "{bad:?}");
    assert!(bad[1].contains("`best`: not a finite number"), "{bad:?}");
    assert!(bad[2].contains("`best`: not a finite number"), "{bad:?}");
    assert!(bad[3].contains("no field `worst`"), "{bad:?}");
    assert!(bad[4].contains("at most 16384"), "{bad:?}");
    assert_eq!(best(), 41.5, "none of a refused call");
    let often = rec(&c, "set-often").unwrap();
    assert!(
        numbers(&often[0])[0] <= 50.0 && often[1] == "ok",
        "{often:?}"
    );
    rec(&c, "set").unwrap();

    let dir = rec(&c, "dir").unwrap();
    assert!(
        dir[0].ends_with("/plugins/tune") && dir[1] == "0",
        "{dir:?}"
    );
    restart(&c).unwrap();
    r.clock.sleep(Duration::from_secs(1));
    assert_eq!(best(), Value::Null);
    assert_eq!(rec(&c, "dir").unwrap()[1], "1");
    idle(&c);
}

/// The fields of the plugin's object.
fn best(r: &Rig, c: &LocalClient) -> Value {
    r.clock.sleep(Duration::from_millis(600));
    let p = kiseki_api::objects::ObjectsGetParams {
        select: [("ext.tune".to_string(), None)].into(),
    };
    c.call(Call::ObjectsGet(p)).unwrap()["objects"]["ext.tune"]["best"].clone()
}

/// A command that runs during a print may read and set what is the plugin's
/// own. Once the print went on without it, it sets nothing any more.
#[test]
fn a_command_beside_a_print_keeps_things() {
    let (r, c) = Rig::up(21, "beside", "");
    let print = |lines: &str| {
        let moves = "G1 X60 F6000\nG1 X100\n".repeat(12);
        let text = format!("G28\nG90\n{moves}{lines}\n{moves}");
        std::fs::write(r.dir.join("gcode/a.gcode"), text).unwrap();
        let p = serde_json::from_value(serde_json::json!({"file": "a.gcode"})).unwrap();
        c.call(Call::JobStart(p)).unwrap();
        c.wait_state(Duration::from_secs(300), |d| {
            d.summary == kiseki_api::Summary::Idle
        })
        .unwrap();
        let d = serde_json::to_string(&c.state().unwrap().last_job).unwrap();
        assert!(d.contains("\"state\":\"done\""), "{d}");
        d
    };
    print("BESIDE MODE=set\nBESIDE MODE=keep\nBESIDE MODE=times-of");
    assert_eq!(best(&r, &c), 41.5);
    assert!(r.dir.join("plugins/tune/runs").exists());
    let last = print("BESIDE MODE=late");
    assert!(last.contains("went on without"), "{last}");
    r.clock.sleep(Duration::from_secs(5));
    let late = |l: &String| l.contains("late Err(Cancelled(");
    assert_eq!(best(&r, &c), 41.5);
    assert!(crate::host_process::log(&c).iter().any(late));
}

/// A stage that does nothing.
struct Still;

impl MotorOffset for Still {
    fn bounds(&self) -> OffsetBounds {
        OffsetBounds::new(1.0, 1000.0, &[])
    }
    fn eval(&self, _: u32, _: &[f64], _: &[f64], _: &[f64], out: &mut [f64]) {
        out.fill(0.0);
    }
}

/// A connection that takes a second for each batch.
struct Slow(SocketIo, Clock);

impl HostIo for Slow {
    fn send(&self, m: &HostMessage) -> std::io::Result<()> {
        if matches!(m, HostMessage::Binary(_)) {
            self.1.sleep(Duration::from_secs(1));
        }
        self.0.send(m)
    }
    fn recv(&self, wait: Duration) -> std::io::Result<Option<HostMessage>> {
        self.0.recv(wait)
    }
    fn close(&self) {
        self.0.close();
    }
}

/// A host that takes its samples more slowly than they come loses some,
/// counted, and the answer to a call goes before the ones that wait: they
/// would take over a minute. A stage comes off meanwhile, but none goes on.
#[test]
fn a_slow_host_loses_samples_and_its_answers_do_not_wait() {
    let (r, c) = Rig::start(kiseki_time::World::new(15), "slow", "", MANIFEST, None);
    ready(&c);
    let (ours, theirs) = UnixStream::pair().unwrap();
    let io = SocketIo::new(ours, Some(Duration::from_secs(5))).unwrap();
    let io = Arc::new(Slow(io, r.clock.clone()));
    let h = r.daemon.as_ref().unwrap().handle();
    h.attach_host(io, HostLimits::default()).unwrap();
    let m = h.machine().unwrap();
    let control = OffsetControl {
        min: 0.0,
        max: 1.0,
        value: 1.0,
    };
    m.motor_offset_install(0, Arc::new(Still), &[control])
        .unwrap();
    // The machine's own calls: they may wait for its lock, which only a
    // participant of the virtual world can. Done while the host sleeps.
    type Todo = Box<dyn FnOnce(&kiseki_machine::Machine) + Send>;
    let (todo, asked) = std::sync::mpsc::channel::<Todo>();
    let clock = r.clock.clone();
    r.clock
        .spawn_daemon("machine-calls", move || {
            loop {
                match asked.try_recv() {
                    Ok(f) => f(&m),
                    Err(TryRecvError::Empty) => {}
                    Err(TryRecvError::Disconnected) => return,
                }
                clock.sleep(Duration::from_millis(20));
            }
        })
        .unwrap();
    // Outside the virtual world, like a process.
    #[allow(clippy::disallowed_methods)]
    let host = std::thread::spawn(move || {
        kiseki_ext::Printer::over(theirs, "tune", "1")?.serve(|p, _| {
            let s = p.open_stream(StreamOpenParams {
                source: "accelerometers.toolhead".into(),
                ..Default::default()
            })?;
            p.sleep(Duration::from_secs(20))?;
            // Its controls may be set, also while it moves.
            p.move_to(kiseki_ext::Move {
                x: Some(150.0),
                feed: 20.0,
                ..Default::default()
            })?;
            for v in [0.0, 0.5, 1.0] {
                todo.send(Box::new(move |m| {
                    m.motor_offset_set_controls(0, &[v]).unwrap();
                }))
                .unwrap();
                p.sleep(Duration::from_millis(300))?;
            }
            p.idle()?;
            let (tell, told) = std::sync::mpsc::channel();
            todo.send(Box::new(move |m| {
                m.motor_offset_clear(0).unwrap();
                let e = m.motor_offset_install(0, Arc::new(Still), &[]);
                tell.send(e.unwrap_err()).unwrap();
            }))
            .unwrap();
            p.sleep(Duration::from_secs(1))?;
            let e = told.try_recv().unwrap();
            assert!(e.to_string().contains("stream is open"), "{e}");
            let asked = p.now()?;
            p.position()?;
            let took = p.now()? - asked;
            let (rows, r) = p.close_stream(s)?;
            let all = rows.len() as u64 + r.dropped_samples == r.samples;
            let sorted = rows.is_sorted_by(|a, b| a[0] < b[0]);
            let drained = p.now()? - asked;
            Ok(vec![format!(
                "{took} {} {drained} {all} {sorted}",
                r.dropped_batches
            )])
        })
    });
    let out = rec(&c, "any").unwrap();
    let n = numbers(&out[0]);
    assert!(n[0] < 4.0 && n[1] > 0.0 && n[2] > 60.0, "{out:?}");
    assert!(out[0].ends_with("true true"), "{out:?}");
    drop(c);
    drop(r);
    #[allow(clippy::disallowed_methods)]
    let ended = host.join().unwrap();
    ended.unwrap();
}

/// A stream whose owner forgot it, or failed, is in nobody's way.
#[test]
fn a_stream_left_open_by_an_error_is_closed() {
    let (_r, c) = Rig::up(16, "fail", "");
    let out = rec(&c, "fail").unwrap();
    assert!(out[..3].iter().all(|l| l.contains("9999")), "{out:?}");
    let n = numbers(&out[3]);
    let rate = (n[0] - 1.0) / n[1];
    assert!((rate / 1600.0 - 1.0).abs() < 0.03 && n[2] == 0.0, "{out:?}");
}

/// Start `REC MODE=long` and wait until it says that it moves.
fn long(r: &Rig, c: &LocalClient) -> u64 {
    let before = logged(c, "moves Some(");
    let running = c.send(line("REC MODE=long"));
    for _ in 0..100 {
        if logged(c, "moves Some(") > before {
            return running;
        }
        r.clock.sleep(Duration::from_millis(100));
    }
    panic!("{:?}", log(c));
}

fn pid(r: &Rig, c: &LocalClient) -> u32 {
    r.clock.sleep(Duration::from_millis(300));
    let v = c.state().unwrap().ext["hosts"]["tune"]["pid"].as_u64();
    u32::try_from(v.unwrap()).unwrap()
}

/// A program that is stopped (SIGSTOP), and one that computes on and on,
/// with a stream open and moving: it is killed, the motion ends in order,
/// and the next program can record.
#[test]
fn a_program_that_hangs_leaves_no_stream() {
    let hasty = HostLimits {
        in_session: Duration::from_millis(1500),
        idle: Duration::from_secs(5),
    };
    let world = kiseki_time::World::new(17);
    let (r, c) = Rig::start(world, "hang", "", MANIFEST, Some(hasty));
    ready(&c);
    for mode in ["stop", "hang"] {
        let running = if mode == "stop" {
            let running = long(&r, &c);
            let id = nix::unistd::Pid::from_raw(i32::try_from(pid(&r, &c)).unwrap());
            nix::sys::signal::kill(id, nix::sys::signal::Signal::SIGSTOP).unwrap();
            running
        } else {
            c.send(line("REC MODE=hang"))
        };
        let e = answer(&c, running).unwrap_err();
        assert_eq!(e.code, ErrorCode::Refused, "{mode}: {e:?}");
        assert!(logged(&c, "did not yield within 1.5 s") > 0, "{mode}");
        idle(&c);
        run(&c, "G28 X").unwrap();
        r.clock.sleep(Duration::from_secs(5));
        assert_eq!(rec(&c, "leave").unwrap(), ["left"], "{mode}");
        run(&c, "G28 X").unwrap();
    }
}

/// A config reload waits for the command that records; the session after
/// it has no stream of the one before. A shutdown waits for nothing.
#[test]
fn a_reload_and_a_shutdown_with_a_stream_open() {
    let (r, c) = Rig::up(18, "reload", "");
    let running = long(&r, &c);
    r.next.lock().unwrap().machine.faulted_release = Some(Duration::from_secs(77));
    let other = r.client();
    let reload = other.send(Call::ConfigReload);
    assert_eq!(answer(&c, running).unwrap()["output"][0], "finished");
    let out = answer(&other, reload).unwrap();
    assert_eq!(out["outcome"], "reloaded", "{out}");
    ready(&c);
    r.clock.sleep(Duration::from_secs(1));
    assert_eq!(rec(&c, "leave").unwrap(), ["left"]);
    long(&r, &c);
    let clock = r.clock.clone();
    let before = clock.now();
    drop(r);
    let took = clock.elapsed(before);
    assert!(took < Duration::from_secs(5), "{took:?}");
}

/// A line of G-code with a dwell or an arc has times; a number from before
/// a reconnect is nobody's.
#[test]
fn handles_of_lines_and_of_another_connection() {
    let macros = "gcode-macro \"WIG\" {\n    gcode \"\"\"\n        G1 X40 F3000\n        G4 P100\n        G1 X60 F3000\n        \"\"\"\n}\n";
    let (_r, c) = Rig::up(19, "handles", macros);
    let open = || {
        c.call(Call::SessionOpen).unwrap()["session"]
            .as_u64()
            .unwrap()
    };
    let call = |session: u64, l: &str| {
        let p = kiseki_api::ext::SessionCallParams {
            session,
            gcode: Some(l.into()),
            ..Default::default()
        };
        c.call(Call::SessionCall(p)).unwrap()["moves"].as_u64()
    };
    let session = open();
    let wig = call(session, "WIG").unwrap();
    let arc = call(session, "G2 X60 Y100 I20 J0 F1200").unwrap();
    assert_eq!(call(session, "G4 P100"), None);
    call(session, "M400");
    let t = times(&c, &[wig, arc]);
    let (wig_t, arc_t) = (t[0].clone().unwrap(), t[1].clone().unwrap());
    assert!(!wig_t.cut_short && wig_t.cruise.is_some(), "{wig_t:?}");
    // The whole circle takes over 6 s, none of it at constant speed for a
    // motor.
    assert!(!arc_t.cut_short, "{arc_t:?}");
    assert!(arc_t.end.unwrap() - arc_t.start.unwrap() > 6.0);
    assert!(arc_t.cruise.is_none_or(|c| c.end - c.start < 0.2));
    c.call(Call::SessionClose(kiseki_api::ext::SessionCloseParams {
        session,
    }))
    .unwrap();
    c.call(Call::SessionReconnect).unwrap();
    ready(&c);
    let session = open();
    let new = call(session, "G1 X50 F3000").unwrap();
    assert!(new > arc);
    for old in [wig, arc] {
        let p = MotionMovesParams { moves: vec![old] };
        let e = c.call(Call::MotionMoves(p)).unwrap_err();
        assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    }
}

/// A plugin that sets its object as often as it may does nothing to a print:
/// the queue is as full, and the motion is the same.
#[test]
fn a_busy_object_does_not_disturb_a_print() {
    let print = |start: &str| {
        let world = kiseki_time::World::new(20);
        let (r, c) = Rig::start(world, start, "", MANIFEST, Some(HostLimits::default()));
        std::fs::write(r.dir.join("tune/start"), start).unwrap();
        ready(&c);
        restart(&c).unwrap();
        r.clock.sleep(Duration::from_secs(1));
        let text: String = (0..700)
            .map(|i| {
                format!(
                    "G1 X{} Y{} F6000\n",
                    60.0 + f64::from(i % 2) * 0.8,
                    60.0 + f64::from(i) * 0.02
                )
            })
            .collect();
        std::fs::write(r.dir.join("gcode/a.gcode"), format!("G28\n{text}")).unwrap();
        let p = serde_json::from_value(serde_json::json!({"file": "a.gcode"})).unwrap();
        c.call(Call::JobStart(p)).unwrap();
        c.wait_state(Duration::from_secs(300), |d| d.summary == Summary::Idle)
            .unwrap();
        let p = kiseki_api::objects::ObjectsGetParams {
            select: [("ext.tune".to_string(), None)].into(),
        };
        let set = c.call(Call::ObjectsGet(p)).unwrap()["objects"]["ext.tune"]["best"].clone();
        let m = r.daemon.as_ref().unwrap().handle().machine().unwrap();
        let s = m.motion_stats();
        let least = s
            .min_buffered_interval
            .iter()
            .copied()
            .fold(f64::MAX, f64::min);
        (set, s.moves, s.runs, s.planned_s, least, s.below_guarantee)
    };
    let quiet = print("ok");
    let busy = print("state");
    println!("{quiet:?}\n{busy:?}");
    assert_eq!(quiet.0, Value::Null);
    // 20 a second for as long as it took.
    assert!(busy.0.as_f64().unwrap() > 15.0 * busy.3, "{busy:?}");
    assert_eq!((quiet.1, quiet.2), (busy.1, busy.2));
    assert!((quiet.3 - busy.3).abs() < 1e-6);
    assert!(busy.4 > quiet.4 - 0.02, "{quiet:?} {busy:?}");
    assert_eq!(quiet.5, busy.5);
}
