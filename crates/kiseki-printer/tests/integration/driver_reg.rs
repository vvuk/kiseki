// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `driver.reg.*`, the motor facts of `steppers.<name>` and the motor
//! events, on the daemon in virtual time: whose turn it is (a job, a
//! session, `needs`), and that a client that follows them can relate MSCNT
//! to a position.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::ext::{Rig, close, in_session, line, open, root, run};
use crate::standin::{self, idle, move_x};
use kiseki_api::driver::{
    DriverRegReadParams, DriverRegResult, DriverRegWriteParams, MotorChange, MotorsEvent,
};
use kiseki_api::objects::{ObjectsGetParams, ObjectsGetResult};
use kiseki_api::{
    ApiError, Call, ErrorCode, HomeParams, JobStartParams, Notification, Summary, Topic,
    TopicsParams,
};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::{Daemon, DaemonOptions, HostLimits, LocalClient};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MSCNT: u8 = 0x6A;

fn read(motor: &str) -> Call {
    Call::DriverRegRead(DriverRegReadParams {
        motor: motor.into(),
        reg: MSCNT,
    })
}

fn write(motor: &str, reg: u8, value: u32) -> Call {
    let motor = motor.into();
    Call::DriverRegWrite(DriverRegWriteParams { motor, reg, value })
}

fn result(v: Result<Value, ApiError>) -> DriverRegResult {
    serde_json::from_value(v.unwrap()).unwrap()
}

fn stepper(c: &LocalClient, name: &str) -> Value {
    let id = format!("steppers.{name}");
    let v = c
        .call(Call::ObjectsGet(ObjectsGetParams {
            select: [(id.clone(), None)].into(),
        }))
        .unwrap();
    let mut r: ObjectsGetResult = serde_json::from_value(v).unwrap();
    r.objects.remove(&id).unwrap()
}

fn follow(c: &LocalClient) {
    c.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::Event],
    }))
    .unwrap();
    c.take_notifications();
}

fn motor_events(c: &LocalClient) -> Vec<MotorsEvent> {
    c.take_notifications()
        .into_iter()
        .filter_map(|n| match n {
            Notification::Event(e) => e.motors,
            _ => None,
        })
        .collect()
}

#[test]
fn a_register_relates_to_the_position_through_the_facts() {
    let (r, c) = Rig::up(70, "regs-facts", &[]);
    let f = stepper(&c, "stepper-x");
    assert_eq!(f["driver"], json!("tmc2209"));
    for (field, is) in [
        ("microsteps", json!(16)),
        ("chopper", json!("stealthchop")),
        ("sense_ohm", json!(0.11)),
    ] {
        assert_eq!(f[field], is, "{field}: {f}");
    }
    for field in ["interpolate", "run_current", "steps_per_mm", "direction"] {
        assert!(!f[field].is_null(), "{field}: {f}");
    }
    let step = f["mscnt_step"].as_i64().unwrap();
    assert_eq!(step.abs(), 16);
    let a = result(c.call(read("stepper-x")));
    for x in ["17.3", "12.1", "33.33"] {
        run(&c, &format!("G1 X{x} F6000")).unwrap();
        let b = result(c.call(read("stepper-x")));
        assert_ne!(a.usteps, b.usteps);
        let want = i64::from(a.value) + step * (b.usteps - a.usteps);
        assert_eq!(i64::from(b.value), want.rem_euclid(1024));
        let now = stepper(&c, "stepper-x");
        assert_eq!(now["usteps"], json!(b.usteps));
        assert_eq!(now["reference_epoch"], json!(b.reference_epoch));
        // `direction`: which way `usteps` counts as `mm` grows.
        let mm = now["mm"].as_f64().unwrap() - f["mm"].as_f64().unwrap();
        let us = (b.usteps - f["usteps"].as_i64().unwrap()) as f64;
        let want = us * f["direction"].as_f64().unwrap() / f["steps_per_mm"].as_f64().unwrap();
        assert!((mm - want).abs() < 0.02, "{mm} {want}");
    }
    // Refusals of the machine come through with the method's name.
    for call in [
        read("nobody"),
        write("stepper-x", 0x6C, 0),
        write("stepper-x", 0x60, 0),
    ] {
        let e = c.call(call).unwrap_err();
        assert_eq!(e.code, ErrorCode::Refused);
        assert!(e.message.starts_with("driver.reg."), "{}", e.message);
    }
    drop(r);
}

#[test]
fn with_a_session_open_only_its_owner_reads_and_only_at_rest() {
    let (r, c) = Rig::up(71, "regs-session", &[]);
    let other = r.client();
    let s = open(&c);
    result(c.call(read("stepper-x")));
    let e = other.call(read("stepper-x")).unwrap_err();
    assert_eq!(e.code, ErrorCode::State);
    assert!(e.message.contains("another client"), "{}", e.message);
    c.call(in_session(s, move_x(60.0, 50.0))).unwrap();
    let e = c.call(read("stepper-x")).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused);
    assert!(e.message.contains("queued or running"), "{}", e.message);
    // Behind an `idle` that has not been answered it is not run early.
    let i = c.send(in_session(s, idle()));
    let e = c.call(read("stepper-x")).unwrap_err();
    assert!(e.message.contains("calls to run"), "{}", e.message);
    c.wait(Some(i), Duration::from_secs(30)).unwrap();
    result(c.call(read("stepper-x")));
    c.call(close(s)).unwrap();
    result(other.call(read("stepper-x")));
}

/// A start macro reads MSCNT once its session is idle; nobody else does
/// during the job, and nobody at all while it is paused.
#[test]
fn in_a_job_only_the_jobs_own_command_reads() {
    let (r, c) = Rig::up(72, "regs-job", &[]);
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = seen.clone();
    r.host("regs", move |h, _| {
        let say = |r: Result<Value, ApiError>| {
            log.lock().unwrap().push(match r {
                Ok(_) => "read".into(),
                Err(e) => e.message,
            });
        };
        h.x(30.0, 20.0).map_err(|e| e.message)?;
        let r = h.call(read("stepper-x"));
        say(r);
        h.idle().map_err(|e| e.message)?;
        let r = h.call(read("stepper-x"));
        say(r);
        // Long enough for the pause to come in a move, then at rest.
        h.sleep(5.0);
        h.x(60.0, 5.0).map_err(|e| e.message)?;
        h.idle().map_err(|e| e.message)?;
        let r = h.call(read("stepper-x"));
        say(r);
        Ok(Vec::new())
    });
    c.call(Call::JobStart(JobStartParams {
        file: String::new(),
        run: Some("REGS".into()),
    }))
    .unwrap();
    r.clock.sleep(Duration::from_secs(4));
    {
        let s = seen.lock().unwrap();
        assert_eq!(s.len(), 2, "{s:?}");
        assert!(s[0].contains("queued or running"), "{s:?}");
        assert_eq!(s[1], "read");
    }
    let e = c.call(read("stepper-x")).unwrap_err();
    assert_eq!(e.code, ErrorCode::State);
    assert!(e.message.contains("during a job"), "{}", e.message);
    c.call(Call::JobPause).unwrap();
    c.wait_state(Duration::from_secs(30), |d| d.summary == Summary::Paused)
        .unwrap();
    let e = c.call(read("stepper-x")).unwrap_err();
    assert!(e.message.contains("paused"), "{}", e.message);
    c.call(Call::JobResume).unwrap();
    c.wait_state(Duration::from_secs(60), |d| d.last_job.is_some())
        .unwrap();
    assert_eq!(seen.lock().unwrap().last().unwrap(), "read");
    result(c.call(read("stepper-x")));
}

const SET_TOFF: &str = "SET_TMC_FIELD STEPPER=stepper-x FIELD=toff VALUE=3";
const SG_TUNE: &str = "STALLGUARD_TUNE AXIS=x";

fn names_the_word(r: Result<Value, ApiError>, word: &str) {
    let e = r.unwrap_err();
    assert_eq!(e.code, ErrorCode::Forbidden, "{}", e.message);
    let says = format!("does not say needs \"{word}\"");
    assert!(e.message.contains(&says), "{}", e.message);
}

/// A write that got as far as the machine: this driver has no table.
fn reached_the_machine(r: Result<Value, ApiError>) {
    let e = r.unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{}", e.message);
    assert!(e.message.contains("not open to writes"), "{}", e.message);
}

/// Reading and writing are words of their own, and neither includes the
/// other.
#[test]
fn a_plugin_needs_the_word_for_it() {
    let (r, c) = Rig::up(73, "regs-needs", &[]);
    r.host("reader", |h, _| {
        names_the_word(h.call(read("stepper-x")), "driver-registers");
        names_the_word(h.call(write("stepper-x", 0x60, 0)), "driver-write");
        Ok(vec!["ok".into()])
    });
    r.host("regs", |h, _| {
        result(h.call(read("stepper-x")));
        names_the_word(h.call(write("stepper-x", 0x60, 0)), "driver-write");
        names_the_word(h.call(line(SET_TOFF)), "driver-write");
        names_the_word(h.gcode(SET_TOFF).map(|_| Value::Null), "driver-write");
        if let Err(e) = h.gcode(SG_TUNE) {
            assert_ne!(e.code, ErrorCode::Forbidden, "{}", e.message);
        }
        Ok(vec!["ok".into()])
    });
    r.host("writer", |h, _| {
        names_the_word(h.call(read("stepper-x")), "driver-registers");
        names_the_word(h.gcode(SG_TUNE).map(|_| Value::Null), "driver-registers");
        reached_the_machine(h.call(write("stepper-x", 0x60, 0)));
        h.gcode(SET_TOFF).map_err(|e| e.message)?;
        Ok(vec!["ok".into()])
    });
    for command in ["PEEK", "REGS", "WRITE"] {
        assert_eq!(run(&c, command).unwrap(), ["ok"], "{command}");
    }
    drop(r);
}

/// The words are for plugins: a client needs none, and a macro is the
/// printer owner's, whoever calls it.
#[test]
fn clients_and_macros_need_no_word_to_write() {
    let (r, c) = Rig::up(76, "regs-no-word", &[]);
    reached_the_machine(c.call(write("stepper-x", 0x60, 0)));
    run(&c, SET_TOFF).unwrap();
    run(&c, "TOFF").unwrap();
    // `tune` has `motion` alone.
    r.host("tune", |h, _| {
        names_the_word(h.gcode(SET_TOFF).map(|_| Value::Null), "driver-write");
        h.gcode("TOFF").map_err(|e| e.message)?;
        Ok(vec!["ok".into()])
    });
    assert_eq!(run(&c, "TUNE").unwrap(), ["ok"]);
    drop(r);
}

/// Every lost reference is an event with the motors' places, and shows in
/// the state by a new epoch; the state is there before the event.
#[test]
fn a_client_sees_every_lost_reference() {
    let (r, c) = Rig::up(74, "regs-events", &[]);
    // Those of the bring-up.
    r.clock.sleep(Duration::from_millis(600));
    follow(&c);
    let epoch = |c: &LocalClient| stepper(c, "stepper-x")["reference_epoch"].as_u64().unwrap();
    let home = |axis: &str| {
        c.call(Call::MachineHome(HomeParams {
            axes: vec![axis.into()],
        }))
        .unwrap();
    };
    let mut last = epoch(&c);
    let mut next = |what: MotorChange, axis: Option<&str>| {
        r.clock.sleep(Duration::from_millis(600));
        let e = motor_events(&c);
        assert_eq!(e.len(), 1, "{e:?}");
        assert_eq!((e[0].change, e[0].axis.as_deref()), (what, axis));
        let x = e[0].motors.iter().find(|m| m.name == "stepper-x").unwrap();
        let now = stepper(&c, "stepper-x");
        assert_eq!(json!(x.reference_epoch), now["reference_epoch"]);
        if what != MotorChange::Faulted {
            assert_eq!(json!(x.usteps), now["usteps"]);
        }
        assert_ne!(x.reference_epoch, last, "{what:?}");
        last = x.reference_epoch;
    };
    // Homed before, homed again: `homed` alone would not show it.
    home("x");
    next(MotorChange::Homed, Some("x"));
    run(&c, "G1 X50 F6000").unwrap();
    r.clock.sleep(Duration::from_millis(600));
    assert_eq!(motor_events(&c), []);
    c.call(line("M84")).unwrap();
    next(MotorChange::Disabled, None);
    c.call(Call::MachineEnable).unwrap();
    next(MotorChange::Enabled, None);
    home("x");
    next(MotorChange::Homed, Some("x"));
    // Again: every motor is on, nothing is lost.
    c.call(Call::MachineEnable).unwrap();
    r.clock.sleep(Duration::from_millis(600));
    assert_eq!(motor_events(&c), []);
    // Stopped in a move: no position until the recover has read it, and
    // that one is another epoch's.
    let id = c.send(line("G1 X150 F1200"));
    r.clock.sleep(Duration::from_secs(2));
    let before = epoch(&c);
    c.call(Call::Estop).unwrap();
    c.wait(Some(id), Duration::from_secs(5)).expect("answered");
    r.clock.sleep(Duration::from_millis(600));
    let e = motor_events(&c);
    assert_eq!(e.len(), 1, "{e:?}");
    assert_eq!(e[0].change, MotorChange::Faulted);
    assert!(e[0].motors.iter().all(|m| m.usteps.is_none()));
    assert_eq!(stepper(&c, "stepper-x")["usteps"], json!(null));
    let d = c.state().unwrap().diagnostics.clone().unwrap();
    assert!(!d.motors.is_empty() && d.motors.iter().all(|m| m.usteps.is_none()));
    let stopped = epoch(&c);
    assert_ne!(stopped, before);
    c.call(Call::MachineRecover).unwrap();
    r.clock.sleep(Duration::from_millis(600));
    let e = motor_events(&c);
    assert_eq!(e.len(), 1, "{e:?}");
    assert_eq!(e[0].change, MotorChange::Recovered);
    let x = &e[0].motors[0];
    let now = stepper(&c, "stepper-x");
    assert_eq!(json!(x.usteps), now["usteps"]);
    assert!(x.usteps.is_some() && x.reference_epoch > stopped);
    // The end of a session releases the motors; a new session's epochs are
    // above every earlier one's.
    let top = epoch(&c);
    c.call(Call::SessionReconnect).unwrap();
    c.wait_state(Duration::from_secs(30), |d| d.summary == Summary::Idle)
        .unwrap();
    r.clock.sleep(Duration::from_millis(600));
    let e = motor_events(&c);
    let what: Vec<_> = e.iter().map(|e| e.change).collect();
    assert_eq!(what, [MotorChange::Disabled, MotorChange::DriverSetup]);
    assert!(e[0].motors.iter().all(|m| m.usteps.is_none()));
    assert!(e[0].motors[0].reference_epoch > top);
    assert!(epoch(&c) > e[0].motors[0].reference_epoch);
}

/// The simulated Sovol Zero, up with its motors released, with the plugins
/// `writer` (needs driver-write alone) and `regs` (driver-registers alone).
struct Zero {
    clock: kiseki_time::Clock,
    daemon: Daemon,
    client: LocalClient,
    /// A stepper with a TMC5160.
    name: String,
    dir: std::path::PathBuf,
}

fn zero(seed: u64, tag: &str) -> Zero {
    let dir = std::env::temp_dir().join(format!("kiseki-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut top = String::from("format-version 1\ninclude \"sovol-zero-sim.kdl\"\n");
    for (plugin, command, word) in [
        ("writer", "WRITE", "driver-write"),
        ("regs", "REGS", "driver-registers"),
    ] {
        std::fs::create_dir_all(dir.join(plugin)).unwrap();
        std::fs::write(
            dir.join(plugin).join("plugin.kdl"),
            format!(
                r#"plugin "{plugin}" version="1.0" api=0 license="MPL-2.0"
extension exec="{plugin}"
needs "{word}"
command "{command}"
"#
            ),
        )
        .unwrap();
        top += &format!("plugin \"{plugin}\" path=\"{plugin}\"\n");
    }
    std::fs::write(dir.join("top.kdl"), top).unwrap();
    let clock = kiseki_time::World::new(seed);
    let (source, _sim) = kiseki_printer::sim_source(SimOptions {
        clock: Some(clock.clone()),
        seed,
        ..SimOptions::default()
    });
    let cfg = PrinterConfig::load(
        dir.join("top.kdl"),
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards"), root().join("configs/sim")],
            include_dirs: vec![root().join("configs/sim"), root().join("configs/printers")],
            ..Default::default()
        },
    )
    .unwrap();
    let cfg = kiseki_machine::sim::with_model_calibration(cfg);
    let name = cfg
        .steppers
        .iter()
        .find(|s| {
            s.driver
                .as_ref()
                .is_some_and(|d| d.kind == kiseki_config::ModuleKind::Tmc5160)
        })
        .unwrap()
        .name
        .clone();
    let daemon = Daemon::spawn(&clock, DaemonOptions::new("regs", Ok(cfg), source, &dir)).unwrap();
    let client = daemon.handle().client();
    client
        .wait_state(Duration::from_secs(30), |d| d.summary == Summary::Idle)
        .expect("idle");
    assert_eq!(stepper(&client, &name)["driver"], json!("tmc5160"));
    Zero {
        clock,
        daemon,
        client,
        name,
        dir,
    }
}

/// The microstep table of a TMC5160, with the motors released.
#[test]
fn a_microstep_table_is_written_through_the_daemon() {
    let z = zero(75, "regs-table");
    let (c, name) = (&z.client, &z.name);
    let r = result(c.call(write(name, 0x69, 0x00F7_0000)));
    assert_eq!(r.value, 0x00F7_0000);
    // Write-only: it cannot be read back.
    let back = Call::DriverRegRead(DriverRegReadParams {
        motor: name.clone(),
        reg: 0x69,
    });
    assert_eq!(c.call(back).unwrap_err().code, ErrorCode::Refused);
    c.call(Call::MachineEnable).unwrap();
    let e = c.call(write(name, 0x69, 0)).unwrap_err();
    assert!(e.message.contains("release them first"), "{}", e.message);
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
    z.daemon.shutdown();
    let _ = std::fs::remove_dir_all(&z.dir);
}

/// `driver-write` is enough for a plugin to write a table, and
/// `driver-registers` is not.
#[test]
fn a_plugin_with_driver_write_writes_a_microstep_table() {
    let z = zero(77, "regs-plugin-table");
    let limits = || HostLimits {
        in_session: Duration::from_secs(5),
        idle: Duration::from_secs(5),
    };
    let motor = z.name.clone();
    let writer = standin::start(
        &z.daemon.handle(),
        "writer",
        limits(),
        Box::new(move |h, _| {
            let r = result(h.call(write(&motor, 0x69, 0x00F7_0000)));
            assert_eq!(r.value, 0x00F7_0000);
            Ok(vec!["ok".into()])
        }),
    );
    let motor = z.name.clone();
    let regs = standin::start(
        &z.daemon.handle(),
        "regs",
        limits(),
        Box::new(move |h, _| {
            names_the_word(h.call(write(&motor, 0x69, 0x00F7_0000)), "driver-write");
            Ok(vec!["ok".into()])
        }),
    );
    z.clock.sleep(Duration::from_millis(50));
    for command in ["WRITE", "REGS"] {
        assert_eq!(run(&z.client, command).unwrap(), ["ok"], "{command}");
    }
    z.daemon.shutdown();
    writer.check();
    regs.check();
    let _ = std::fs::remove_dir_all(&z.dir);
}
