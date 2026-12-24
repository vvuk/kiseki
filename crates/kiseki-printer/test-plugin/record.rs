// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The commands of the plugin `rec`: streams, the times of moves, and what
//! a plugin keeps (`tests/integration/streams.rs`).

use kiseki_ext::kiseki_api::ext::{SessionCallParams, StreamCloseParams};
use kiseki_ext::kiseki_api::{HomeParams, ResonanceParams};
use kiseki_ext::{
    Call, Command, Error, Move, MoveHandle, MoveTimes, Past, Printer, Row, StateValue, Stream,
    StreamOpenParams, Value,
};
use std::time::Duration;

fn x(p: &mut Printer, x: f64, feed: f64) -> Result<MoveHandle, Error> {
    p.move_to(Move {
        x: Some(x),
        feed,
        ..Default::default()
    })
}

fn open(p: &mut Printer, seconds: Option<f64>) -> Result<Stream, Error> {
    p.open_stream(StreamOpenParams {
        source: "accelerometers.toolhead".into(),
        seconds,
        ..Default::default()
    })
}

/// The strength of frequency `f` in X, its amplitude in g.
fn tone(rows: &[Row], f: f64) -> f64 {
    let n = rows.len().max(1) as f64;
    let mean = rows.iter().map(|r| r[1]).sum::<f64>() / n;
    let (mut s, mut c) = (0.0, 0.0);
    for r in rows {
        let w = std::f64::consts::TAU * f * r[0];
        s += (r[1] - mean) * w.sin();
        c += (r[1] - mean) * w.cos();
    }
    2.0 * s.hypot(c) / n
}

fn cruise(t: &MoveTimes) -> Result<(f64, f64, f64), Error> {
    let c = t.cruise.as_ref().ok_or("no constant part")?;
    Ok((c.start, c.end, c.speed))
}

/// A slow line, a shake of short moves, and a line again, in one recording.
fn sweep(p: &mut Printer) -> Result<Vec<String>, Error> {
    p.gcode("G1 X60 F6000")?;
    p.idle()?;
    let s = open(p, None)?;
    p.sleep(Duration::from_millis(300))?;
    let first = x(p, 110.0, 50.0)?;
    let shake: Vec<MoveHandle> = (0..40)
        .map(|i| x(p, if i % 2 == 0 { 109.0 } else { 110.0 }, 300.0))
        .collect::<Result<_, _>>()?;
    let last = x(p, 60.0, 50.0)?;
    let (a, z) = (p.move_times(first)?, p.move_times(last)?);
    let (b, y) = (p.move_times(shake[0])?, p.move_times(shake[39])?);
    let (b, y) = (b.start.ok_or("no start")?, y.end.ok_or("no end")?);
    let f = 20.0 / (y - b);
    let before = p.cruise_samples(&s, &a)?;
    let during = p.samples(&s, b, y)?;
    let after = p.cruise_samples(&s, &z)?;
    let close = p.close_stream(s)?;
    let (ac, zc) = (cruise(&a)?, cruise(&z)?);
    Ok(vec![
        format!("f {f}"),
        format!("before {} {}", tone(&before, f), before.len()),
        format!("during {} {}", tone(&during, f), during.len()),
        format!("after {} {}", tone(&after, f), after.len()),
        format!("first {} {}", ac.1 - ac.0, ac.2),
        format!("last {} {}", zc.1 - zc.0, zc.2),
        serde_json::to_string(&close.1).map_err(|e| e.to_string())?,
    ])
}

/// How late the samples show that a move begins, and that its constant part
/// does and ends, ms.
fn edges(p: &mut Printer) -> Result<Vec<String>, Error> {
    p.gcode("G1 X40 F6000")?;
    p.idle()?;
    let s = open(p, None)?;
    p.sleep(Duration::from_secs(2))?;
    let h = x(p, 140.0, 100.0)?;
    let t = p.move_times(h)?;
    let (from, to) = (t.start.ok_or("no start")?, t.end.ok_or("no end")?);
    let c = cruise(&t)?;
    let rows = p.samples(&s, from - 0.05, to + 0.1)?;
    p.close_stream(s)?;
    // The mean of X from `a` to `b` after `at`, in g.
    let mean = |at: f64, a: f64, b: f64| {
        let v: Vec<f64> = rows
            .iter()
            .filter(|r| (at + a..at + b).contains(&r[0]))
            .map(|r| r[1])
            .collect();
        v.iter().sum::<f64>() / v.len().max(1) as f64
    };
    Ok(vec![format!(
        "{} {} {} {}",
        mean(from, -0.03, 0.0),
        mean(from, 0.0, c.0 - from),
        mean(c.0, 0.0, c.1 - c.0),
        mean(c.1, 0.0, to - c.1),
    )])
}

/// Where the toolhead and the first motor were in a move, by its constant
/// part and by the history; then what the history says of other times.
fn history(p: &mut Printer) -> Result<Vec<String>, Error> {
    let h = x(p, 60.0, 50.0)?;
    let t = p.move_times(h)?;
    let c = t.cruise.ok_or("no constant part")?;
    let end = t.end.ok_or("no end")?;
    let mut times = Vec::new();
    let mut want = Vec::new();
    for k in 0..=1500 {
        let d = (c.end - c.start) * f64::from(k) / 1500.0;
        times.push(c.start + d);
        want.push(d);
    }
    times.push(end + 0.5);
    let r = p.positions_at(&times)?;
    let name = &r.steppers[0];
    let m = c.motors.get(name).ok_or("no such motor")?;
    let along = (60.0 - c.position[0]).signum() * c.speed;
    let (mut off_mm, mut off_usteps) = (0.0f64, 0.0f64);
    for (at, d) in r.positions.iter().zip(&want) {
        let Past::At(at) = at else {
            return Err(format!("{at:?}").into());
        };
        let x = at.position[0].ok_or("not homed")?;
        off_mm = off_mm.max((x - c.position[0] - along * d).abs());
        off_usteps = off_usteps.max((at.usteps[0] - m.usteps - m.speed * d).abs() / m.speed.abs());
        if at.reference_epochs[0] != m.reference_epoch {
            return Err("another epoch".into());
        }
    }
    let last = r.positions.last();
    let early = p.positions_at(&[-1.0])?.positions;
    Ok(vec![
        format!("{off_mm} {off_usteps}"),
        format!("{} {}", r.positions.len(), p.now()? - end),
        format!("{last:?}"),
        format!("{early:?}"),
    ])
}

/// What is refused while a stream is open; each with its error.
fn refused(p: &mut Printer) -> Result<Vec<String>, Error> {
    let mut out = Vec::new();
    let mut say = |what: &str, r: Result<(), Error>| {
        out.push(match r {
            Ok(()) => format!("{what}: ok"),
            Err(e) => format!("{what}: {e}"),
        });
    };
    x(p, 30.0, 50.0)?;
    let r = open(p, None).map(drop);
    say("open moving", r);
    p.idle()?;
    let bad = StreamOpenParams {
        source: "heaters.bed".into(),
        ..Default::default()
    };
    let r = p.open_stream(bad).map(drop);
    say("open other", r);
    let s = open(p, None)?;
    let r = open(p, None).map(drop);
    say("open twice", r);
    let r = p.home(&["x"]);
    say("home", r);
    for l in [
        "G28",
        "PROBE",
        "G4 P10",
        "G1 X31",
        "M400",
        "BED_MESH_CALIBRATE",
    ] {
        let r = p.gcode(l).map(drop);
        say(l, r);
    }
    let r = p.read_driver_register("main:X", 0x6A).map(drop);
    say("register", r);
    let r = p
        .call::<Value>(&Call::ResonanceMeasure(ResonanceParams::default()))
        .map(drop);
    say("measure", r);
    p.close_stream(s)?;
    let r = p.home(&["x"]);
    say("home after", r);
    let r = p.call::<Value>(&Call::StreamClose(StreamCloseParams { stream: 99 }));
    say("close none", r.map(drop));
    Ok(out)
}

/// The commands that keep something.
fn keep(p: &mut Printer, mode: &str) -> Result<Vec<String>, Error> {
    let mut set = |v: StateValue| match p.set_state(&[("best", v)]) {
        Ok(()) => "ok".to_string(),
        Err(e) => e.to_string(),
    };
    match mode {
        "set" => Ok(vec![set(41.5.into())]),
        "times-of" => {
            let m = kiseki_ext::kiseki_api::ext::MotionMovesParams { moves: Vec::new() };
            p.call::<Value>(&kiseki_ext::Call::MotionMoves(m))?;
            let close = StreamCloseParams { stream: 1 };
            for call in [
                Call::StreamOpen(StreamOpenParams::default()),
                Call::StreamClose(close),
            ] {
                match p.call::<Value>(&call) {
                    Err(Error::Api(e)) if e.code == kiseki_ext::ErrorCode::Forbidden => {}
                    r => return Err(format!("{}: {r:?}", call.method()).into()),
                }
            }
            Ok(Vec::new())
        }
        // Works on after its time in a print.
        "late" => {
            let until = p.now()? + 3.0;
            while p.now()? < until {}
            let r = p.set_state(&[("best", 9.into())]);
            p.log(kiseki_ext::Level::Info, &format!("late {r:?}"))?;
            r.map(|()| Vec::new())
        }
        "set-bad" => Ok(vec![
            set("x".into()),
            set(f64::NAN.into()),
            set(f64::INFINITY.into()),
            p.set_state(&[("best", 1.into()), ("worst", 1.into())])
                .map_or_else(|e| e.to_string(), |()| "ok".into()),
            p.set_state(&[("note", "x".repeat(20_000).into())])
                .map_or_else(|e| e.to_string(), |()| "ok".into()),
        ]),
        "set-often" => {
            let n = (0..100).filter(|i| set((*i).into()) == "ok").count();
            p.sleep(Duration::from_secs(1))?;
            Ok(vec![format!("{n}"), {
                match p.set_state(&[("best", None::<f64>.into())]) {
                    Ok(()) => "ok".into(),
                    Err(e) => e.to_string(),
                }
            }])
        }
        _ => {
            let d = p.data_dir()?;
            let f = d.join("runs");
            let n = std::fs::read_to_string(&f).map_or(0, |t| t.len());
            std::fs::write(&f, "x".repeat(n + 1))?;
            Ok(vec![d.display().to_string(), format!("{n}")])
        }
    }
}

pub fn run(p: &mut Printer, c: &Command) -> Result<Vec<String>, Error> {
    match c.param::<String>("MODE")?.as_str() {
        "sweep" => sweep(p),
        "edges" => edges(p),
        "refused" => refused(p),
        "history" => history(p),
        // Its time limit comes while it moves.
        "limit" => {
            let s = open(p, Some(3.0))?;
            x(p, 150.0, 20.0)?;
            let rows = p.samples(&s, 0.0, f64::INFINITY)?;
            let (rest, r) = p.close_stream(s)?;
            let span = rows.last().map_or(0.0, |r| r[0]) - rows.first().map_or(0.0, |r| r[0]);
            // The machine is free again.
            p.home(&["x"])?;
            Ok(vec![format!(
                "{span} {} {:?} {}",
                rest.len(),
                r.ended,
                r.samples
            )])
        }
        // Left to the end of the command, which moves on.
        "leave" => {
            let _s = open(p, None)?;
            x(p, 60.0, 50.0)?;
            Ok(vec!["left".into()])
        }
        // A helper that fails with the stream open: the next thing done
        // closes it. One that fails within `with_stream` leaves none.
        "fail" => {
            let helper = |p: &mut Printer| -> Result<(), Error> {
                let _s = open(p, None)?;
                x(p, 9999.0, 50.0).map(drop)
            };
            let mut out = Vec::new();
            for _ in 0..2 {
                out.push(helper(p).map_or_else(|e| e.to_string(), |()| "ok".into()));
            }
            p.home(&["x"])?;
            let of = StreamOpenParams {
                source: "accelerometers.toolhead".into(),
                ..Default::default()
            };
            let r = p.with_stream(of.clone(), |p, _| x(p, 9999.0, 50.0));
            out.push(r.map_or_else(|e| e.to_string(), |_| "ok".into()));
            p.home(&["x"])?;
            let ((rows, t), lost) = p.with_stream(of, |p, s| {
                let (_, h) = p.gcode_moves("G1 X60 F3000")?;
                let t = p.move_times(h)?;
                Ok((p.cruise_samples(s, &t)?.len(), t))
            })?;
            let c = t.cruise.ok_or("no constant part")?;
            out.push(format!("{rows} {} {}", c.end - c.start, lost.lost));
            Ok(out)
        }
        // Computes without an end while it records.
        "hang" => {
            let _s = open(p, None)?;
            x(p, 200.0, 10.0)?;
            std::thread::sleep(Duration::from_secs(60));
            Ok(Vec::new())
        }
        // Until somebody ends it, or it itself.
        mode @ ("long" | "die") => {
            let _s = open(p, None)?;
            let h = x(p, 200.0, 10.0)?;
            let after = x(p, 20.0, 10.0)?;
            p.sleep(Duration::from_secs(3))?;
            if mode == "die" {
                std::process::exit(3);
            }
            p.log(
                kiseki_ext::Level::Info,
                &format!("moves {:?} {:?}", h.0, after.0),
            )?;
            p.idle()?;
            Ok(vec!["finished".into()])
        }
        // Everything sent at once.
        "burst" => {
            let session = c.session;
            let op = |p: &mut Printer, o: SessionCallParams| {
                p.send(&Call::SessionCall(SessionCallParams { session, ..o }))
            };
            let s = p.send(&Call::StreamOpen(StreamOpenParams {
                source: "accelerometers.toolhead".into(),
                ..Default::default()
            }))?;
            let to = Move {
                x: Some(40.0),
                feed: 50.0,
                ..Default::default()
            };
            let m = op(
                p,
                SessionCallParams {
                    move_to: Some(to),
                    ..Default::default()
                },
            )?;
            let stream = p.answer(s)?["stream"].as_u64().unwrap_or_default();
            let c = p.send(&Call::StreamClose(StreamCloseParams { stream }))?;
            let home = op(
                p,
                SessionCallParams {
                    home: Some(HomeParams {
                        axes: vec!["x".into()],
                    }),
                    ..Default::default()
                },
            )?;
            for a in [m, c, home] {
                p.answer(a)?;
            }
            Ok(vec!["in order".into()])
        }
        mode => keep(p, mode),
    }
}
