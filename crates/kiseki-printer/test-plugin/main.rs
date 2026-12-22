// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The extension of a test plugin (`tests/integration/host_process.rs`),
//! built with the client crate as a real one is. The command's `MODE` says
//! what it does; how it begins is in the file `start` of its directory, or
//! else in the option `start`.
#![allow(clippy::disallowed_methods, clippy::panic)]

use kiseki_ext::kiseki_api::GcodeRunParams;
use kiseki_ext::{Call, Command, Error, Level, Move, Next, Printer};
use serde_json::Value;
use std::os::fd::AsFd as _;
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
}

fn moves(p: &mut Printer, n: u32, feed: f64) -> Result<(), Error> {
    for i in 1..=n {
        x(p, 10.0 + f64::from(i), feed)?;
    }
    Ok(())
}

fn run(p: &mut Printer, c: &Command) -> Result<Vec<String>, Error> {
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
