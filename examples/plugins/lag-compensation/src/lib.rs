// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The motion stage: each motor runs ahead by `lag * velocity`.
//!
//! Kiseki loads this library and calls [`Lead::eval`] while it prints. The
//! plugin's program (`main.rs`) sends the numbers that an instance is made
//! of, one instance for each motor.

use kiseki_stage::{FromParams, MotorOffset, OffsetBounds, export_motor_offset};

/// The stage of one motor.
#[derive(Debug, Clone, PartialEq)]
pub struct Lead {
    /// By how much the motor runs ahead, seconds.
    pub lag: f64,
    /// The largest lead, microsteps.
    pub max_offset: f64,
    /// How fast the lead may change, microsteps per second.
    pub max_rate: f64,
}

impl Lead {
    /// The bytes that [`FromParams::from_params`] understands: the three
    /// numbers as text. The format is this plugin's own; Kiseki passes the
    /// bytes on as they are.
    pub fn to_params(&self) -> Vec<u8> {
        format!("{} {} {}", self.lag, self.max_offset, self.max_rate).into_bytes()
    }
}

impl FromParams for Lead {
    fn from_params(params: &[u8]) -> Result<Self, String> {
        let text = std::str::from_utf8(params).map_err(|e| e.to_string())?;
        let numbers: Result<Vec<f64>, _> = text.split(' ').map(str::parse).collect();
        match numbers.as_deref() {
            Ok(&[lag, max_offset, max_rate]) if lag >= 0.0 && max_offset >= 0.0 => Ok(Self {
                lag,
                max_offset,
                max_rate,
            }),
            _ => Err(format!("not a lag and its two limits: `{text}`")),
        }
    }
}

impl MotorOffset for Lead {
    /// What the stage promises. Kiseki stops the print when it is broken.
    fn bounds(&self) -> OffsetBounds {
        OffsetBounds::new(self.max_offset, self.max_rate, &[])
    }

    /// The speed alone counts, so the stage runs on when a motor is homed.
    fn uses_position(&self) -> bool {
        false
    }

    fn eval(&self, _motor: u32, controls: &[f64], _pos: &[f64], vel: &[f64], out: &mut [f64]) {
        // In the order of plugin.kdl.
        let &[gain, enabled] = controls else {
            return out.fill(0.0);
        };
        let lag = self.lag * gain * enabled;
        for (offset, v) in out.iter_mut().zip(vel) {
            *offset = (lag * v).clamp(-self.max_offset, self.max_offset);
        }
    }
}

export_motor_offset!(Lead);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_leads_by_the_lag_and_keeps_its_limit() {
        let sent = Lead {
            lag: 0.001,
            max_offset: 10.0,
            max_rate: 5000.0,
        };
        let lead = Lead::from_params(&sent.to_params()).unwrap();
        assert_eq!(lead, sent);
        let vel = [0.0, 4000.0, -4000.0, 1e6];
        let at = |controls: &[f64]| {
            let mut out = [9.0; 4];
            lead.eval(0, controls, &[0.0; 4], &vel, &mut out);
            out
        };
        assert_eq!(at(&[1.0, 1.0]), [0.0, 4.0, -4.0, 10.0]);
        assert_eq!(at(&[0.5, 1.0]), [0.0, 2.0, -2.0, 10.0]);
        assert_eq!(at(&[1.0, 0.0]), [0.0; 4]);
    }

    #[test]
    fn bytes_that_are_not_its_own_are_refused() {
        for bytes in ["", "0.001", "a b c", "-1 1 1", "nan 1 1", "1 2 3 4"] {
            assert!(Lead::from_params(bytes.as_bytes()).is_err(), "{bytes}");
        }
    }
}
