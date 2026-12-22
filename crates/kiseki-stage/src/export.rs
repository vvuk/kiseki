// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The library's side of the ABI: a Rust [`MotorOffset`](crate::MotorOffset)
//! behind the functions of a [`MotorOffsetV1`]. No panic leaves them.
// The other side of these functions is `load`, or any caller that keeps to
// the contract in `abi`.
#![allow(unsafe_code)]

use crate::abi::{ABI, ErrBuf, FAILED, Instance, MotorOffsetV1, OK, OffsetBounds};
use crate::{FromParams, declared};
use std::panic::{AssertUnwindSafe, catch_unwind};

/// Export `$stage`, a type that implements [`MotorOffset`](crate::MotorOffset)
/// and [`FromParams`], as the stage of this library. Once per library.
#[macro_export]
macro_rules! export_motor_offset {
    ($stage:ty) => {
        const _: () = {
            ::core::assert!(
                ::core::cfg!(panic = "unwind"),
                "a stage library must be built with panic = \"unwind\": \
                 a panic that aborts would end the daemon"
            );
            static TABLE: $crate::abi::MotorOffsetV1 = $crate::export::table::<$stage>();
            // SAFETY: the name is this ABI's own, and a library that defines
            // it twice does not link.
            #[allow(unsafe_code)]
            #[unsafe(no_mangle)]
            extern "C" fn kiseki_stage_motor_offset_v1() -> *const $crate::abi::MotorOffsetV1 {
                &raw const TABLE
            }
        };
    };
}

/// The functions of `T`.
pub const fn table<T: FromParams>() -> MotorOffsetV1 {
    MotorOffsetV1 {
        abi: ABI,
        size: size_of::<MotorOffsetV1>() as u32,
        bounds_size: size_of::<OffsetBounds>() as u32,
        err_size: size_of::<ErrBuf>() as u32,
        create: Some(create::<T>),
        bounds: Some(bounds::<T>),
        eval: Some(eval::<T>),
        destroy: Some(destroy::<T>),
    }
}

/// Run `f`; a panic is its error.
fn caught<R>(f: impl FnOnce() -> Result<R, String>) -> Result<R, String> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|p| {
        Err(match p.downcast::<String>() {
            Ok(s) => format!("panic: {s}"),
            Err(p) => {
                let s = p.downcast_ref::<&str>().copied();
                if s.is_none() {
                    // Any other type may panic when it is dropped.
                    std::mem::forget(p);
                }
                format!("panic: {}", s.unwrap_or("of no text"))
            }
        })
    })
}

unsafe extern "C" fn create<T: FromParams>(
    params: *const u8,
    len: usize,
    err: *mut ErrBuf,
) -> *mut Instance {
    // SAFETY: the caller passes `len` readable bytes.
    let params = unsafe { std::slice::from_raw_parts(params, len) };
    match caught(|| T::from_params(params)) {
        Ok(t) => Box::into_raw(Box::new(t)).cast(),
        Err(e) => {
            // SAFETY: `err` is the caller's buffer, valid for this call.
            unsafe { &mut *err }.set(&e);
            std::ptr::null_mut()
        }
    }
}

unsafe extern "C" fn bounds<T: FromParams>(
    instance: *const Instance,
    out: *mut OffsetBounds,
    err: *mut ErrBuf,
) -> u32 {
    // SAFETY: `instance` is from `create::<T>` and not destroyed; it is only
    // ever shared.
    let t = unsafe { &*instance.cast::<T>() };
    match caught(|| Ok(declared(t))) {
        Ok(b) => {
            // SAFETY: `out` is writable.
            unsafe { out.write(b) };
            OK
        }
        Err(e) => {
            // SAFETY: as in `create`.
            unsafe { &mut *err }.set(&e);
            FAILED
        }
    }
}

#[allow(clippy::too_many_arguments)] // the ABI's
unsafe extern "C" fn eval<T: FromParams>(
    instance: *const Instance,
    motor: u32,
    controls: *const f64,
    n_controls: usize,
    n: usize,
    pos: *const f64,
    vel: *const f64,
    out: *mut f64,
    err: *mut ErrBuf,
) -> u32 {
    use std::slice::{from_raw_parts, from_raw_parts_mut};
    // SAFETY: as in `bounds`.
    let t = unsafe { &*instance.cast::<T>() };
    // SAFETY: the caller passes arrays of these lengths; `out` overlaps none
    // of the others and holds initialised values.
    let (controls, pos, vel, out) = unsafe {
        (
            from_raw_parts(controls, n_controls),
            from_raw_parts(pos, n),
            from_raw_parts(vel, n),
            from_raw_parts_mut(out, n),
        )
    };
    match caught(|| {
        t.eval(motor, controls, pos, vel, out);
        Ok(())
    }) {
        Ok(()) => OK,
        Err(e) => {
            // SAFETY: as in `create`.
            unsafe { &mut *err }.set(&e);
            FAILED
        }
    }
}

unsafe extern "C" fn destroy<T: FromParams>(instance: *mut Instance) {
    // SAFETY: `instance` is from `create::<T>`, and this is its last use.
    let t = unsafe { Box::from_raw(instance.cast::<T>()) };
    let _ = caught(|| {
        drop(t);
        Ok(())
    });
}
