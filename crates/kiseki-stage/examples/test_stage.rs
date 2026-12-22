// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//! The stage library of the tests. Its parameters are a line of text:
//!
//! * `lead S`: ahead by S seconds, 16 microsteps at most;
//! * `speed S`: the same, declared as a stage that does not use the position;
//! * `ripple AMP PERIOD TOP`: a sine over `PERIOD` microsteps of travel,
//!   gone at rest and above `TOP` microsteps/s;
//! * `wait PATH S`: `lead S`, which is made only once the file `PATH.go` is
//!   there (20 s at most); `PATH.in` says that it waits, `PATH.gone` that it
//!   was dropped;
//! * `S A B`, numbers alone: `speed S`, for a plugin that sends its own
//!   stage these (`examples/plugins/lag-compensation`);
//! * `panic`: panics in every `eval`;
//! * anything else is refused.
//!
//! Its first control is a gain. At exactly [`TRAP`] `eval` panics, which no
//! check at install finds; a second control, if there is one, is a factor.
#![allow(clippy::panic, missing_docs)]

use kiseki_stage::{Band, FromParams, MotorOffset, OffsetBounds, export_motor_offset};
use std::f64::consts::TAU;

/// The gain at which it panics.
const TRAP: f64 = 0.77;
const LEAD_MAX: f64 = 16.0;

enum Stage {
    Lead(f64),
    Speed(f64),
    Waited(f64, String),
    Ripple { amp: f64, period: f64, top: f64 },
    Panic,
}

impl FromParams for Stage {
    fn from_params(params: &[u8]) -> Result<Self, String> {
        let text = std::str::from_utf8(params).map_err(|e| e.to_string())?;
        let mut words = text.split_whitespace();
        let kind = words.next().unwrap_or_default();
        if kind == "wait" {
            let path = words.next().ok_or("no path")?;
            let s = words.next().and_then(|s| s.parse().ok()).ok_or("no S")?;
            return wait(path).map(|()| Self::Waited(s, path.into()));
        }
        if let Ok(s) = kind.parse() {
            return Ok(Self::Speed(s));
        }
        let v = words
            .map(|w| w.parse::<f64>().map_err(|e| format!("`{w}`: {e}")))
            .collect::<Result<Vec<_>, _>>()?;
        match (kind, v.as_slice()) {
            ("lead", [s]) => Ok(Self::Lead(*s)),
            ("speed", [s]) => Ok(Self::Speed(*s)),
            ("ripple", [amp, period, top]) => Ok(Self::Ripple {
                amp: *amp,
                period: *period,
                top: *top,
            }),
            ("panic", []) => Ok(Self::Panic),
            ("panic-in-create", []) => panic!("the test asked for it"),
            _ => Err(format!("no such table: `{text}`")),
        }
    }
}

impl MotorOffset for Stage {
    fn bounds(&self) -> OffsetBounds {
        match *self {
            // Gains go up to 1.5.
            Self::Lead(_) | Self::Speed(_) | Self::Waited(..) | Self::Panic => {
                OffsetBounds::new(LEAD_MAX, 4000.0, &[])
            }
            Self::Ripple { amp, period, top } => {
                let rate = 1.5 * amp * TAU * top / period;
                let band = Band {
                    max_speed: top,
                    ripple: period,
                };
                OffsetBounds::new(1.5 * amp, rate.max(15.0 * amp), &[band])
            }
        }
    }

    fn uses_position(&self) -> bool {
        !matches!(self, Self::Speed(_))
    }

    fn eval(&self, _motor: u32, controls: &[f64], pos: &[f64], vel: &[f64], out: &mut [f64]) {
        let gain = controls.first().copied().unwrap_or(1.0);
        assert!(gain != TRAP, "at the trap");
        let gain = gain * controls.get(1).copied().unwrap_or(1.0);
        for ((o, p), v) in out.iter_mut().zip(pos).zip(vel) {
            *o = match *self {
                Self::Lead(s) | Self::Waited(s, _) => (gain * s * v).clamp(-LEAD_MAX, LEAD_MAX),
                // Beyond the limit with any position but 0.
                Self::Speed(s) => (gain * s * v).clamp(-LEAD_MAX, LEAD_MAX) + 1e3 * p,
                Self::Ripple { amp, period, top } => {
                    // Full from a tenth of `top` to half of it.
                    let x = v.abs() / top;
                    let fade = (10.0 * x).min(2.0 - 2.0 * x).clamp(0.0, 1.0);
                    gain * amp * fade * (TAU * p / period).sin()
                }
                Self::Panic => panic!("in eval, as the test asked"),
            };
        }
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if let Self::Waited(_, path) = self {
            let _ = std::fs::write(format!("{path}.gone"), "");
        }
    }
}

#[allow(clippy::disallowed_methods)] // real files
fn wait(path: &str) -> Result<(), String> {
    std::fs::write(format!("{path}.in"), "").map_err(|e| e.to_string())?;
    for _ in 0..2000 {
        if std::path::Path::new(&format!("{path}.go")).exists() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    Err("nobody let it go on".into())
}

export_motor_offset!(Stage);
