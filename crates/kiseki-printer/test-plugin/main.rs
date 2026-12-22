// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The extension of a test plugin (`tests/integration/host_process.rs`),
//! built with the client crate as a real one is. The command's `MODE` says
//! what it does; how it begins is in the file `start` of its directory, or
//! else in the option `start`.
#![allow(clippy::disallowed_methods, clippy::panic)]

mod record;

use kiseki_ext::kiseki_api::ext::{StageClearParams, StageConfigureParams};
use kiseki_ext::kiseki_api::objects::{ObjectsGetParams, ObjectsGetResult};
use kiseki_ext::kiseki_api::{Ack, GcodeRunParams, HeaterSetTargetParams};
use kiseki_ext::{Call, Command, Error, Level, Move, Next, Printer};
use serde_json::Value;
use std::io::Write as _;
use std::os::fd::AsFd as _;
use std::os::unix::net::UnixStream;
use std::process::{Stdio, exit};
use std::time::Duration;

fn main() -> Result<(), Error> {
    if std::env::args()
        .next()
        .is_some_and(|a| a.ends_with("other"))
    {
        // Says hello under another plugin's name.
        return Printer::connect("other", "0.1")?.serve(run);
    }
    let start = std::fs::read_to_string("start").ok();
    if start.as_deref() == Some("slow") {
        std::thread::sleep(Duration::from_millis(1500));
    }
    if start.as_deref() == Some("deaf") {
        // Without the client crate's own watch on the connection.
        let s = std::io::stdin().as_fd().try_clone_to_owned()?;
        let r = Printer::over(s.into(), "tune", "0.1")?.serve(run);
        std::thread::sleep(Duration::from_secs(30));
        return r;
    }
    let mut p = Printer::connect("tune", "0.1")?;
    let start = match start {
        Some(s) => s,
        None => p.option("start")?,
    };
    match start.as_str() {
        "exit" => exit(4),
        // Deaf to everything, the end of the connection included.
        "stuck" => std::thread::sleep(Duration::from_secs(30)),
        // A session of its own, outside any command, once the machine is up.
        "motion" => {
            ready(&mut p)?;
            p.session(|p| x(p, 20.0, 100.0))?;
            let at = p.position()?.live.x.unwrap_or_default();
            p.log(Level::Info, &format!("moved to {at:.1}"))?;
        }
        "own" => own(&mut p)?,
        // What it asks for is queued behind its own command.
        "late" | "late-line" => {
            ready(&mut p)?;
            p.sleep(Duration::from_secs(5))?;
            return installer(p, start == "late-line");
        }
        "installer" => return installer(p, false),
        "epochs" => return epochs(p),
        "self" => {
            ready(&mut p)?;
            let r = p.call::<Value>(&line("TUNE N=0"));
            p.log(Level::Info, &format!("self {r:?}"))?;
        }
        // A session opened by hand, forgotten after an error.
        "leak" => {
            ready(&mut p)?;
            p.call::<Value>(&Call::SessionOpen)?;
            p.log(Level::Info, "leaked")?;
        }
        "busy" => return busy(p),
        "mute" => return mute(p),
        "state" => return state(p),
        "keep-stage" => return keep_stage(p),
        // Configures at once, outside any session, with what the file `own`
        // says.
        "own-stage" => {
            let text = std::fs::read_to_string("own")?;
            let r = p.configure_stage("lead", "stepper-x", text.as_bytes(), &[], None, "");
            p.log(Level::Info, &format!("own `{text}`: {r:?}"))?;
        }
        _ => eprintln!("up"),
    }
    p.serve(run)
}

fn line(l: &str) -> Call {
    Call::GcodeRun(GcodeRunParams { line: l.into() })
}

fn ready(p: &mut Printer) -> Result<(), Error> {
    p.subscribe([("machine".to_string(), None)].into())?;
    p.wait_for(Duration::from_secs(600), |o| {
        o.get("machine").is_some_and(|m| m["state"] == "ready")
    })?;
    Ok(())
}

/// Sessions of its own that somebody aborts: while it sleeps, and in a
/// loop of moves; then one that runs to its end.
fn own(p: &mut Printer) -> Result<(), Error> {
    ready(p)?;
    for sleeps in [true, false] {
        let r: Result<(), Error> = p.session(|p| {
            for i in 0.. {
                x(p, 10.0 + f64::from(i % 2) * 20.0, 5.0)?;
                if sleeps {
                    p.sleep(Duration::from_secs(20))?;
                }
            }
            Ok(())
        });
        p.log(Level::Info, &format!("own: {r:?}"))?;
        p.sleep(Duration::from_secs(1))?;
    }
    // An error in it closes it as well.
    let r = p.session(|p| x(p, 9999.0, 5.0));
    let outside = matches!(&r, Err(Error::Api(e)) if e.message.contains("outside"));
    p.log(Level::Info, &format!("own: {outside}"))?;
    let r = p.session(|p| x(p, 15.0, 50.0));
    p.log(Level::Info, &format!("own: {r:?}"))
}

/// Serves commands, and moves to X 33 whenever X was homed.
fn installer(mut p: Printer, by_line: bool) -> Result<(), Error> {
    p.subscribe([("toolhead".to_string(), None)].into())?;
    let mut installed = false;
    loop {
        let homed = p.objects()["toolhead"]["homed"]["x"] == true;
        installed &= homed;
        if homed && !installed {
            let r = if by_line {
                p.call::<Value>(&line("G1 X33 F6000")).map(|_| ())
            } else {
                p.session(|p| x(p, 33.0, 100.0))
            };
            installed = r.is_ok();
            p.log(Level::Info, &format!("install: {r:?}"))?;
        }
        match p.next_command_until(None) {
            Next::Command(c) => {
                let r = run(&mut p, &c);
                p.finish(&c, r)?;
            }
            Next::Changed | Next::Time => {}
            Next::Closed => return Ok(()),
        }
    }
}

/// Says every reference epoch of X that it finds in the state.
fn epochs(mut p: Printer) -> Result<(), Error> {
    let of = "steppers.stepper-x";
    let fields = vec!["reference_epoch".to_string()];
    p.subscribe([(of.to_string(), Some(fields))].into())?;
    let mut last = Value::Null;
    loop {
        let now = p.objects().get(of).map(|o| o["reference_epoch"].clone());
        let now = now.unwrap_or_default();
        if now != last {
            p.log(Level::Info, &format!("epoch {now}"))?;
            last = now;
        }
        match p.next_command_until(None) {
            Next::Command(c) => {
                let r = run(&mut p, &c);
                p.finish(&c, r)?;
            }
            Next::Changed | Next::Time => {}
            Next::Closed => return Ok(()),
        }
    }
}

/// Sets a field of its object as often as it may.
fn state(mut p: Printer) -> Result<(), Error> {
    let mut n = 0;
    loop {
        p.set_state(&[("best", n.into())])?;
        n += 1;
        let until = p.now()? + 0.05;
        match p.next_command_until(Some(until)) {
            Next::Command(c) => {
                let r = run(&mut p, &c);
                p.finish(&c, r)?;
            }
            Next::Changed | Next::Time => {}
            Next::Closed => return Ok(()),
        }
    }
}

/// Computes for longer at a time than a command may.
fn busy(mut p: Printer) -> Result<(), Error> {
    loop {
        p.log(Level::Info, "computing")?;
        std::thread::sleep(Duration::from_millis(3000));
        let until = p.now()? + 0.01;
        match p.next_command_until(Some(until)) {
            Next::Command(c) => {
                let r = run(&mut p, &c);
                p.finish(&c, r)?;
            }
            Next::Changed | Next::Time => {}
            Next::Closed => return Ok(()),
        }
    }
}

fn x(p: &mut Printer, x: f64, feed: f64) -> Result<(), Error> {
    p.move_to(Move {
        x: Some(x),
        feed,
        ..Default::default()
    })
    .map(|_| ())
}

fn moves(p: &mut Printer, n: u32, feed: f64) -> Result<(), Error> {
    for i in 1..=n {
        x(p, 10.0 + f64::from(i), feed)?;
    }
    Ok(())
}

/// Serves commands, and configures its stage whenever X is homed and the
/// stage is not there or is muted.
fn keep_stage(mut p: Printer) -> Result<(), Error> {
    p.subscribe(
        [
            ("toolhead".to_string(), None),
            ("ext.tune".to_string(), None),
        ]
        .into(),
    )?;
    loop {
        let homed = p.objects()["toolhead"]["homed"]["x"] == true;
        let on = &p.objects()["ext.tune"]["stages"][0]["motors"][0];
        let muted = on["muted"].as_str().map(String::from);
        if homed && (on.is_null() || muted.is_some()) {
            let r = p.configure_stage("lead", "stepper-x", b"lead 0.0005", &[], None, "");
            // A refusal: it moves, or a command goes first. Tried again.
            if r.is_ok() {
                p.log(Level::Info, &format!("kept, it was {muted:?}"))?;
            }
        }
        let until = p.last_now() + 1.0;
        match p.next_command_until(Some(until)) {
            Next::Command(c) => {
                let r = run(&mut p, &c);
                p.finish(&c, r)?;
            }
            Next::Changed | Next::Time => {}
            Next::Closed => return Ok(()),
        }
    }
}

/// The motor's `reference_epoch` now.
fn epoch(p: &mut Printer, motor: &str) -> Result<Option<u64>, Error> {
    let id = format!("steppers.{motor}");
    let r: ObjectsGetResult = p.call(&Call::ObjectsGet(ObjectsGetParams {
        select: [(id.clone(), None)].into(),
    }))?;
    Ok(r.objects[&id]["reference_epoch"].as_u64())
}

/// `STAGE`: calls of its motion stages.
fn stage(p: &mut Printer, c: &Command) -> Result<Vec<String>, Error> {
    let (name, motor, text): (String, String, String) =
        (c.param("NAME")?, c.param("MOTOR")?, c.param("TEXT")?);
    let gain: f64 = c.param("GAIN")?;
    let given = [(c.param::<String>("CONTROL")?, gain)];
    let given: Vec<(&str, f64)> = given
        .iter()
        .filter(|g| g.1 >= 0.0)
        .map(|(n, v)| (n.as_str(), *v))
        .collect();
    match c.param::<String>("DO")?.as_str() {
        // As a plugin should: at rest.
        "configure" => {
            p.idle()?;
            p.configure_stage(&name, &motor, text.as_bytes(), &given, None, &text)?;
        }
        "configure-moving" => {
            x(p, 60.0, 5.0)?;
            p.configure_stage(&name, &motor, text.as_bytes(), &given, None, &text)?;
        }
        "clear" => {
            p.idle()?;
            p.clear_stage(&name, &motor)?;
        }
        // In the name of the plugin TEXT.
        "clear-of" => {
            p.idle()?;
            p.call::<Ack>(&Call::StageClear(StageClearParams {
                stage: name,
                motor,
                plugin: Some(text),
            }))?;
        }
        "set" => p.set_stage(&name, (motor != "all").then_some(motor.as_str()), &given)?,
        // One that does not look at what its wait returned.
        "ignore" => {
            let _ = p.idle();
        }
        // With the epoch that it measured with; X is homed in between when
        // the GAIN is 0.
        "configure-measured" => {
            p.idle()?;
            let epoch = epoch(p, &motor)?;
            if given.iter().any(|g| g.1 == 0.0) {
                p.gcode("G28 X")?;
                p.idle()?;
            }
            p.configure_stage(&name, &motor, text.as_bytes(), &[], epoch, "")?;
        }
        // The bytes are missing, or are others than were said.
        "broken" => {
            let call = Call::StageConfigure(StageConfigureParams {
                stage: name,
                motor,
                params_len: 9,
                ..Default::default()
            });
            let first = p.send(&call)?;
            p.now()?;
            let second = p.send(&call)?;
            let frame = [&[1, 3, 0, 0, 0][..], b"abcabc"];
            let mut s = UnixStream::from(std::io::stdin().as_fd().try_clone_to_owned()?);
            s.write_all(frame[0])?;
            s.write_all(&frame[1][..3])?;
            // Bytes for nobody.
            s.write_all(frame[0])?;
            s.write_all(&frame[1][3..])?;
            return Ok([first, second]
                .map(|id| format!("{:?}", p.answer(id)))
                .to_vec());
        }
        _ => {}
    }
    let v = serde_json::to_string(&p.stages()?).unwrap_or_default();
    Ok(vec![v])
}

/// Does not answer a command that was broken off, as a program without the
/// client crate might.
fn mute(mut p: Printer) -> Result<(), Error> {
    while let Some(c) = p.next_command() {
        let r = run(&mut p, &c);
        if p.cancelled().is_none() {
            p.finish(&c, r)?;
        }
    }
    Ok(())
}

/// `STILL`: a command that promises not to move.
fn still(p: &mut Printer, c: &Command) -> Result<Vec<String>, Error> {
    let (what, n): (String, f64) = (c.param("DO")?, c.param("N")?);
    match what.as_str() {
        "gain" => p.set_stage("lead", None, &[("gain", n)])?,
        "sleep" => {
            p.log(Level::Info, "sleeps")?;
            let r = p.sleep(Duration::from_secs_f64(n));
            p.log(Level::Info, &format!("slept {r:?}"))?;
        }
        // Does not look at the end of its session.
        "deaf" => {
            let until = p.now()? + n;
            while p.now()? < until {}
            let r = p.call::<Value>(&heater(200.0));
            p.log(Level::Info, &format!("late {r:?}"))?;
            let r = p.set_stage("lead", None, &[("gain", 0.3)]);
            p.log(Level::Info, &format!("late set {r:?}"))?;
            r?;
        }
        // Sets a control, and does not answer for a while.
        "gain-deaf" => {
            p.set_stage("lead", None, &[("gain", 0.4)])?;
            let until = p.now()? + n;
            while p.now()? < until {}
        }
        "estop" => {
            p.call::<Value>(&Call::Estop)?;
        }
        // Everything that it must not do.
        "try" => {
            let mut out = Vec::new();
            let mut said = |what: &str, r: Result<(), Error>| {
                out.push(match r {
                    Err(Error::Api(e)) => format!("{what}: {:?}", e.code),
                    r => format!("{what}: {r:?}"),
                });
            };
            said("move", x(p, 60.0, 50.0));
            said("home", p.home(&["x"]));
            said("idle", p.idle());
            for l in ["G1 X60", "G91", "M104 S200", "M106 S255", "M400"] {
                said(l, p.gcode(l).map(|_| ()));
            }
            let calls = [
                line("G1 X60"),
                heater(200.0),
                Call::HeaterOffAll,
                Call::SessionOpen,
                Call::JobPause,
                Call::JobCancel,
                Call::MachineAbort,
                Call::MachineDisable,
            ];
            for call in calls {
                said(call.method(), p.call::<Value>(&call).map(|_| ()));
            }
            let r = p.configure_stage("lead", "stepper-x", b"lead 0.0005", &[], None, "");
            said("stage.configure", r);
            said("stage.clear", p.clear_stage("lead", "stepper-x"));
            said("motion.position", p.position().map(|_| ()));
            return Ok(out);
        }
        m => return Err(format!("still: no {m}").into()),
    }
    Ok(vec!["done".into()])
}

fn heater(target: f64) -> Call {
    Call::HeaterSetTarget(HeaterSetTargetParams {
        heater: "extruder".into(),
        target,
    })
}

fn run(p: &mut Printer, c: &Command) -> Result<Vec<String>, Error> {
    if c.name == "STILL" {
        return still(p, c);
    }
    if c.name == "REC" || c.name == "BESIDE" {
        return record::run(p, c);
    }
    if c.name == "STAGE" {
        return stage(p, c);
    }
    let n: u32 = c.param("N")?;
    match c.param::<String>("MODE")?.as_str() {
        "moves" => {
            moves(p, n, 50.0)?;
            Ok(vec![format!("{n} moves")])
        }
        // Everything whose order or time could differ between two runs.
        "story" => {
            p.subscribe([("toolhead".to_string(), None)].into())?;
            for i in 0..n {
                x(p, 20.0 + f64::from(i % 2) * 5.0, 40.0)?;
                eprintln!("line {i}");
                p.sleep(Duration::from_millis(130))?;
                let at = p.position()?.live.x.unwrap_or_default();
                let now = p.now()?;
                // Time stands still in between; that is no reason to wait.
                p.check()?;
                p.check()?;
                p.log(Level::Info, &format!("{i} at {at:.4} {now:.6}"))?;
            }
            let there = p.wait_for(Duration::from_secs(20), |o| {
                o.get("toolhead")
                    .and_then(|t| t["live_position"]["x"].as_f64())
                    .is_some_and(|x| (x - 20.0).abs() < 1e-3 || (x - 25.0).abs() < 1e-3)
            })?;
            Ok(vec![format!("{there} {:.6}", p.now()?)])
        }
        // Longer than the daemon lets a host work.
        "sleep" => {
            p.sleep(Duration::from_millis(2000))?;
            Ok(vec!["slept".into()])
        }
        // Until it is ended; what it learns goes to the log.
        "endless" => {
            let mut i = 0;
            let e = loop {
                i += 1;
                if let Err(e) = x(p, 10.0 + f64::from(i), 5.0) {
                    break e;
                }
            };
            let late = p.gcode("G1 X10");
            p.log(Level::Info, &format!("{e} / {late:?}"))?;
            Err(e)
        }
        "panic" => {
            moves(p, n, 5.0)?;
            panic!("the test asked for it");
        }
        "exit" => {
            moves(p, n, 5.0)?;
            exit(3);
        }
        "hang" => {
            moves(p, n, 5.0)?;
            // Yields once: a tick of the command before may still be unread,
            // and work begun before a command has the longer limit.
            p.now()?;
            loop {
                std::thread::sleep(Duration::from_secs(30));
            }
        }
        // A program it started holds the connection and the output.
        "orphan" => {
            let child = std::process::Command::new("sleep")
                .arg("30")
                .stdin(Stdio::inherit())
                .spawn()?;
            println!("child {}", child.id());
            exit(0);
        }
        "print" => {
            for i in 0..n {
                println!("{i} {}", "x".repeat(200));
            }
            Ok(Vec::new())
        }
        "log" => {
            for i in 0..n {
                p.log(Level::Info, &format!("entry {i}"))?;
            }
            Ok(Vec::new())
        }
        // Calls that wait for the end of this very command.
        "nested" => {
            for call in [line("G1 X30"), Call::SessionOpen, Call::MachineEnable] {
                let r = p.call::<Value>(&call);
                let code = match &r {
                    Err(Error::Api(e)) => format!("{:?}", e.code),
                    r => format!("{r:?}"),
                };
                p.log(Level::Info, &format!("nested {}: {code}", call.method()))?;
            }
            x(p, 30.0, 50.0)?;
            Ok(vec!["nested".into()])
        }
        // A program that outlives the command.
        "child" => {
            let child = std::process::Command::new("sleep")
                .arg("30")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            Ok(vec![child.id().to_string()])
        }
        // MSCNT against the position, from the client crate's calls alone.
        "driver" => {
            let of = "steppers.stepper-x";
            p.subscribe([(of.to_string(), None)].into())?;
            let step = p.objects()[of]["mscnt_step"].as_i64().unwrap_or(0);
            x(p, 20.0, 50.0)?;
            p.idle()?;
            let a = p.read_driver_register("stepper-x", 0x6A)?;
            x(p, 27.3, 50.0)?;
            p.idle()?;
            let b = p.read_driver_register("stepper-x", 0x6A)?;
            let want = i64::from(a.value) + step * (b.usteps - a.usteps);
            let follows = a.usteps != b.usteps && want.rem_euclid(1024) == i64::from(b.value);
            p.home(&["x"])?;
            let c = p.read_driver_register("stepper-x", 0x6A)?;
            let w = p.write_driver_register("stepper-x", 0x60, 0);
            let refused =
                matches!(&w, Err(Error::Api(e)) if e.message.contains("not open to writes"));
            Ok(vec![format!(
                "follows {follows}, same {}, homed {}, refused {refused}",
                a.reference_epoch == b.reference_epoch,
                b.reference_epoch != c.reference_epoch
            )])
        }
        "big" => Ok(vec!["x".repeat(2 << 20)]),
        m => Err(format!("no mode {m}").into()),
    }
}
