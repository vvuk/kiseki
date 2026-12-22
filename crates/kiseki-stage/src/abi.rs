// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The C ABI between the daemon and a stage library: numbers and function
//! pointers. A library exports one function, [`SYMBOL`], that returns its
//! [`MotorOffsetV1`]. It is given no way to call the daemon.
//!
//! A change here that an existing library would not survive raises [`ABI`].
//! A stage written in Rust uses [`crate::export_motor_offset`] and sees
//! nothing of this; one in another language follows the contract of each
//! function below.

/// The number in [`MotorOffsetV1::abi`].
pub const ABI: u32 = 1;

/// The exported function: `extern "C" fn() -> *const MotorOffsetV1`. What it
/// points to stays valid and unchanged for as long as the library is loaded.
pub const SYMBOL: &str = "kiseki_stage_motor_offset_v1";

/// Returned by a function that did what it was asked; anything else is a
/// failure, with its text in the [`ErrBuf`].
pub const OK: u32 = 0;
/// See [`OK`].
pub const FAILED: u32 = 1;

/// A bit of [`OffsetBounds::flags`]: the offset does not depend on the
/// motor's position ([`crate::MotorOffset::uses_position`]). The daemon
/// passes 0 for every position then.
pub const NO_POSITION: u32 = 1;

/// Bytes of text in an [`ErrBuf`].
pub const ERR_TEXT: usize = 1020;

/// One speed range of a stage's ripple.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Band {
    /// Top of the range, microsteps/s of motor speed. It starts at the top
    /// of the band before (the first at 0).
    pub max_speed: f64,
    /// Microsteps of motor travel: in this range the offset repeats no
    /// faster than once per this distance.
    pub ripple: f64,
}

/// What a stage promises about its output, for every input and every
/// control value in the declared ranges.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OffsetBounds {
    /// Microsteps: `|offset|` is never above this.
    pub max_offset: f64,
    /// Microsteps per second: the most the offset adds to the motor's
    /// velocity. The planner keeps this much of the motor's step rate free.
    pub max_rate: f64,
    /// Bands in use; 0: the offset has no ripple.
    pub n_bands: u32,
    /// [`NO_POSITION`] or 0. In Rust leave it 0: the trait has a method for
    /// it. A later version may give more bits a meaning; a stage that sets
    /// one its daemon does not know is refused.
    pub flags: u32,
    /// The ripple by speed, ascending. Above the last band there is none.
    pub bands: [Band; crate::MAX_BANDS],
}

/// A buffer of the daemon's for the text of a failure (UTF-8).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ErrBuf {
    /// Bytes of `text` in use.
    pub len: u32,
    /// The text.
    pub text: [u8; ERR_TEXT],
}

impl Default for ErrBuf {
    fn default() -> Self {
        Self {
            len: 0,
            text: [0; ERR_TEXT],
        }
    }
}

impl ErrBuf {
    /// Put `text` in, cut to what fits.
    pub fn set(&mut self, text: &str) {
        let mut n = text.len().min(ERR_TEXT);
        while !text.is_char_boundary(n) {
            n -= 1;
        }
        self.text[..n].copy_from_slice(&text.as_bytes()[..n]);
        self.len = n as u32;
    }

    /// What it holds, whatever a library wrote there.
    pub fn get(&self) -> String {
        let n = usize::try_from(self.len).unwrap_or(ERR_TEXT).min(ERR_TEXT);
        match n {
            0 => "it gave no reason".into(),
            n => String::from_utf8_lossy(&self.text[..n]).into_owned(),
        }
    }
}

/// An instance of a stage, known to its library only.
#[repr(C)]
#[derive(Debug)]
pub struct Instance {
    _private: [u8; 0],
}

/// [`MotorOffsetV1::create`].
pub type Create =
    unsafe extern "C" fn(params: *const u8, len: usize, err: *mut ErrBuf) -> *mut Instance;
/// [`MotorOffsetV1::bounds`].
pub type Bounds = unsafe extern "C" fn(
    instance: *const Instance,
    out: *mut OffsetBounds,
    err: *mut ErrBuf,
) -> u32;
/// [`MotorOffsetV1::eval`].
pub type Eval = unsafe extern "C" fn(
    instance: *const Instance,
    motor: u32,
    controls: *const f64,
    n_controls: usize,
    n: usize,
    pos: *const f64,
    vel: *const f64,
    out: *mut f64,
    err: *mut ErrBuf,
) -> u32;
/// [`MotorOffsetV1::destroy`].
pub type Destroy = unsafe extern "C" fn(instance: *mut Instance);

/// A library's functions. None of them may unwind into the daemon. Pointers
/// that the daemon passes are aligned and never null, also for no elements,
/// and are valid for the call only.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct MotorOffsetV1 {
    /// [`ABI`]. Read before anything else.
    pub abi: u32,
    /// Bytes of this struct as the library knows it.
    pub size: u32,
    /// Bytes of [`OffsetBounds`] as the library knows it.
    pub bounds_size: u32,
    /// Bytes of [`ErrBuf`] as the library knows it.
    pub err_size: u32,
    /// Make an instance from `len` bytes. Null: refused, with the reason in
    /// `err`. The instance may be used from any thread, by several at once,
    /// until [`Self::destroy`].
    pub create: Option<Create>,
    /// [`crate::MotorOffset::bounds`], into `out`.
    pub bounds: Option<Bounds>,
    /// [`crate::MotorOffset::eval`]: `n` values each at `pos`, `vel` and
    /// `out`, `n_controls` at `controls`. `out` holds initialised values.
    pub eval: Option<Eval>,
    /// Free an instance; it is not used again. From any thread.
    pub destroy: Option<Destroy>,
}
