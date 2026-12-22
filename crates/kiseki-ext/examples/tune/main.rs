// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A small plugin extension: one command that moves the toolhead in
//! squares, each faster than the one before, and a pressure advance that it
//! sets again whenever the printer has been homed. `plugin.kdl` beside this
//! file declares it.
//!
//! A plugin that only serves commands needs no loop of its own:
//! `Printer::connect(...)?.serve(run)` is its whole `main`.

use kiseki_ext::{Command, Error, ErrorCode, Level, Move, Next, Printer};

fn main() -> Result<(), Error> {
    let mut p = Printer::connect("tune", env!("CARGO_PKG_VERSION"))?;
    p.subscribe([("toolhead".to_string(), Some(vec!["homed".to_string()]))].into())?;
    let mut installed = false;
    loop {
        // Releasing the motors loses the homing, and with it what was
        // installed. (Homing a homed axis again does not show here; a
        // stepper's `reference_epoch` changes with it.)
        installed &= homed(&p);
        if homed(&p) && !installed {
            match p.session(install) {
                Ok(()) => installed = true,
                // A command of this plugin came first: serve it, then try
                // again.
                Err(Error::Api(e)) if e.code == ErrorCode::Busy => {}
                // Aborted, or refused, as during a print: not again before
                // the next homing.
                Err(e) => {
                    installed = true;
                    p.log(Level::Warn, &format!("pressure advance not set: {e}"))?;
                }
            }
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

fn homed(p: &Printer) -> bool {
    let axes = p.objects().get("toolhead").map(|t| &t["homed"]);
    axes.is_some_and(|h| ["x", "y", "z"].iter().all(|a| h[a] == true))
}

fn install(p: &mut Printer) -> Result<(), Error> {
    let advance: f64 = p.option("advance")?;
    if advance > 0.0 {
        p.pressure_advance(advance, None)?;
    }
    Ok(())
}

fn run(p: &mut Printer, c: &Command) -> Result<Vec<String>, Error> {
    match c.name.as_str() {
        "TUNE_SQUARES" => squares(p, c),
        other => Err(format!("no command {other}").into()),
    }
}

fn squares(p: &mut Printer, c: &Command) -> Result<Vec<String>, Error> {
    let size: f64 = c.param("SIZE")?;
    let count: u32 = c.param("COUNT")?;
    let feed: f64 = p.option("feed")?;
    let q = p.position()?.queued;
    let (Some(x), Some(y)) = (q.x, q.y) else {
        return Err("home X and Y first".into());
    };
    let mut output = Vec::new();
    for i in 1..=count {
        let feed = feed * f64::from(i);
        // Each call returns once its move is queued: the squares run on as
        // one motion. A cancelled command leaves through the `?`.
        for (dx, dy) in [(size, 0.0), (size, size), (0.0, size), (0.0, 0.0)] {
            p.move_to(Move {
                x: Some(x + dx),
                y: Some(y + dy),
                feed,
                ..Default::default()
            })?;
        }
        output.push(format!("square {i}: {feed} mm/s"));
    }
    p.idle()?;
    Ok(output)
}
