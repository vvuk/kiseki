// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Code whose panic must not end the process: [`contain`] runs it with a
//! thread-local mark set and catches the unwind. The daemon's panic hook
//! (`kiseki_printer::panic_hook`) runs before the unwind and cannot see a
//! `catch_unwind`; it asks [`contained`] instead, prints such a panic and
//! records nothing. A bare `catch_unwind` would keep the thread and still
//! end the daemon.
//!
//! Only code that leaves nothing shared half-changed goes in here: a
//! motion stage (a pure function, `crate::offset`) and the daemon's
//! monitor feed (`kiseki_printer::monitor`).

use std::cell::Cell;

thread_local! {
    static CONTAINED: Cell<bool> = const { Cell::new(false) };
}

/// Whether this thread is running code inside [`contain`] now. Never
/// panics (it runs in the panic hook): a thread-local already gone reads
/// `false`.
pub fn contained() -> bool {
    CONTAINED.try_with(Cell::get).unwrap_or(false)
}

/// Clears the mark however [`contain`]'s closure ends.
struct Mark(bool);

impl Drop for Mark {
    fn drop(&mut self) {
        CONTAINED.with(|c| c.set(self.0));
    }
}

/// Run `f` with the thread's "contained" mark set: a panic in it is
/// caught here and returned as its message. The mark covers `f` alone.
pub fn contain<R>(f: impl FnOnce() -> R) -> Result<R, String> {
    let r = {
        let _mark = Mark(CONTAINED.with(|c| c.replace(true)));
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
    };
    r.map_err(|p| match p.downcast::<String>() {
        Ok(s) => *s,
        Err(p) => {
            let s = p.downcast_ref::<&str>().copied();
            if s.is_none() {
                // Any other type may panic when it is dropped, and that
                // panic would end the thread.
                std::mem::forget(p);
            }
            s.unwrap_or("a panic").to_string()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Bomb;
    impl Drop for Bomb {
        fn drop(&mut self) {
            panic!("in the payload's drop");
        }
    }

    #[test]
    fn a_payload_that_panics_when_dropped_stays_inside() {
        let r = std::panic::catch_unwind(|| contain(|| std::panic::panic_any(Bomb)));
        let r = r.map_err(std::mem::forget);
        assert_eq!(r, Ok(Err("a panic".to_string())));
        assert!(!contained());
        assert_eq!(contain(|| panic!("a")), Err::<(), _>("a".to_string()));
        assert_eq!(contain(|| panic!("{}", 1)), Err::<(), _>("1".to_string()));
        assert_eq!(contain(contained), Ok(true));
    }
}
