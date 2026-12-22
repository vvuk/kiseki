// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The commands of `REC`: the times of moves, and what a plugin keeps (`tests/integration/streams.rs`).

use kiseki_ext::{Command, Error, Printer, StateValue, Value};
use std::time::Duration;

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
    if c.param::<String>("MODE")? == "times" {
        let h = p.move_to(kiseki_ext::Move {
            x: Some(60.0),
            feed: 50.0,
            ..Default::default()
        })?;
        let t = p.move_times(h)?;
        let span = |a: Option<f64>, b: Option<f64>| Some(b? - a?);
        return Ok(vec![format!("{:?} {}", span(t.start, t.end), t.cut_short)]);
    }
    keep(p, &c.param::<String>("MODE")?)
}
