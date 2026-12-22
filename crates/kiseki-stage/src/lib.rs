// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A motion stage of a Kiseki plugin.
//!
//! A stage adds a small position offset to a motor while the printer
//! prints. It is a pure function: the daemon gives it the motor's commanded
//! position and velocity, it returns the offset. A plugin ships it as a
//! shared library that the daemon loads; the plugin's extension configures
//! it (`kiseki-ext`, `Printer::configure_stage`).
//!
//! ```
//! use kiseki_stage::{FromParams, MotorOffset, OffsetBounds, export_motor_offset};
//!
//! /// Ahead of the commanded position by a fixed time.
//! struct Lead {
//!     seconds: f64,
//! }
//!
//! impl MotorOffset for Lead {
//!     fn bounds(&self) -> OffsetBounds {
//!         OffsetBounds::new(16.0, 4000.0, &[])
//!     }
//!     fn uses_position(&self) -> bool {
//!         false
//!     }
//!     fn eval(&self, _motor: u32, controls: &[f64], _pos: &[f64], vel: &[f64], out: &mut [f64]) {
//!         let gain = controls.first().copied().unwrap_or(1.0);
//!         for (o, v) in out.iter_mut().zip(vel) {
//!             *o = (gain * self.seconds * v).clamp(-16.0, 16.0);
//!         }
//!     }
//! }
//!
//! impl FromParams for Lead {
//!     fn from_params(params: &[u8]) -> Result<Self, String> {
//!         let b = params.try_into().map_err(|_| "8 bytes are expected")?;
//!         Ok(Self { seconds: f64::from_le_bytes(b) })
//!     }
//! }
//!
//! export_motor_offset!(Lead);
//! # fn main() {}
//! ```
//!
//! The library's `Cargo.toml` needs `crate-type = ["cdylib"]` and a profile
//! that unwinds (the default): the macro stops the build with
//! `panic = "abort"`, where a panic of the stage would end the daemon.
//!
//! # Units and signs
//!
//! * `pos`: the motor's commanded position in microsteps, after input
//!   shaping and pressure advance: where the motor would be without the
//!   stage. Whole microstep `n` is `[n, n + 1)`, its middle `n + 1/2`.
//!   Always 0 for a stage that does not use it
//!   ([`MotorOffset::uses_position`]).
//! * `vel`: its velocity, microsteps per second, signed like `pos`.
//! * `out`: the offset in microsteps, **added** to `pos`.
//! * `motor`: the index of the `stepper` node in the printer config.
//! * `controls`: the live values of the manifest's `control` nodes, in
//!   manifest order, always within their ranges.

pub mod abi;
pub mod export;
#[cfg(feature = "load")]
pub mod load;

pub use abi::{Band, OffsetBounds};
#[cfg(feature = "load")]
pub use load::StageLibrary;

/// Most live controls a stage may declare.
pub const MAX_CONTROLS: usize = 8;

/// Most speed bands a stage may declare.
pub const MAX_BANDS: usize = 8;

/// Most bytes of parameters a stage is configured with.
pub const MAX_PARAMS: usize = 1 << 20;

impl OffsetBounds {
    /// Bounds with these bands (at most [`MAX_BANDS`] are kept; the count
    /// is kept as given, so more are refused at install).
    pub fn new(max_offset: f64, max_rate: f64, bands: &[Band]) -> Self {
        let mut b = [Band::default(); MAX_BANDS];
        for (to, from) in b.iter_mut().zip(bands) {
            *to = *from;
        }
        Self {
            max_offset,
            max_rate,
            n_bands: u32::try_from(bands.len()).unwrap_or(u32::MAX),
            flags: 0,
            bands: b,
        }
    }

    /// The bands in use.
    pub fn bands(&self) -> &[Band] {
        let n = usize::try_from(self.n_bands).unwrap_or(MAX_BANDS);
        &self.bands[..n.min(MAX_BANDS)]
    }

    /// [`abi::NO_POSITION`] is not set.
    pub fn uses_position(&self) -> bool {
        self.flags & abi::NO_POSITION == 0
    }
}

/// A `motor-offset` stage. Units and signs: the crate's documentation.
///
/// An instance never changes. New parameters make a new instance, which the
/// daemon puts in its place while nothing moves; a number that has to change
/// during a print is a control.
///
/// `eval` runs on the thread that feeds the motors, in calls of at most 64
/// samples while printing, once per motion tick for every motor it is
/// installed on. It may take 1 microsecond per sample on average, at every
/// speed: an install that measures more is refused. While printing a stage
/// is stopped when the time it takes makes the motion late, or when the
/// stages take more than 10 microseconds per sample for long.
pub trait MotorOffset: Send + Sync {
    /// The stage's promise (read once, at install).
    fn bounds(&self) -> OffsetBounds;
    /// Whether the offset depends on the motor's position (read once, at
    /// install). `false`, for one that depends on the velocity alone: `eval`
    /// is given 0 for every position, always, and in return the stage stays
    /// in force when the motor's position reference changes (enabled,
    /// released, homed, after a fault). One that uses the position is off
    /// then, until it is configured again.
    fn uses_position(&self) -> bool {
        true
    }
    /// Pure: the same inputs give the same outputs. No I/O, no locks, no
    /// allocation, no clock. `pos`, `vel` and `out` have the same length;
    /// `out[i]` is the offset for `pos[i]`, `vel[i]`. Must give exactly 0
    /// where `vel[i]` is 0 (checked at install). A panic counts as a
    /// violation: the stage is stopped, and the print with it.
    fn eval(&self, motor: u32, controls: &[f64], pos: &[f64], vel: &[f64], out: &mut [f64]);
}

/// [`MotorOffset::bounds`] with what [`MotorOffset::uses_position`] says in
/// its flags: all that a stage declares.
pub fn declared(stage: &dyn MotorOffset) -> OffsetBounds {
    let mut b = stage.bounds();
    if !stage.uses_position() {
        b.flags |= abi::NO_POSITION;
    }
    b
}

/// How the daemon makes an instance of an exported stage.
pub trait FromParams: MotorOffset + Sized + 'static {
    /// An instance from the bytes that the plugin's extension sent, in
    /// whatever format the two agree on (at most [`MAX_PARAMS`]). The error
    /// is what the extension is told.
    fn from_params(params: &[u8]) -> Result<Self, String>;
}
