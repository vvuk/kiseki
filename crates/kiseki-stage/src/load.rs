// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The daemon's side of the ABI: loading a stage library, and its instances
//! as [`MotorOffset`]s.
//!
//! Loading a library is running it: its constructors run in the daemon, and
//! nothing here protects against one that is hostile or that writes through
//! a bad pointer. What is checked is what goes wrong by accident: a file
//! that is no library, one that was copied half, another ABI, a missing
//! function.
//!
//! **A library is never unloaded.** An instance may be in use on the motion
//! thread, and code of a library may be reachable in ways nobody counts (a
//! thread-local destructor). A file that has changed is loaded beside the old
//! one, which costs its size once per change. A library that is refused after
//! its constructors ran stays loaded like any other, and its refusal is kept
//! with it.
//!
//! **One library is loaded at a time.** A constructor that does not return
//! holds up every other plugin's loading. No lock of ours changes that: the
//! dynamic linker holds its own while constructors run.
//!
//! **The daemon runs a copy.** The file is read into anonymous memory and
//! loaded from there. The code that runs therefore does not change when
//! somebody copies a new build over the file, which would otherwise crash
//! the daemon in the middle of a print; and the dynamic linker, which knows
//! libraries by name, takes the new build for a new library.
#![allow(unsafe_code)]

use crate::abi::{self, ErrBuf, Instance, MotorOffsetV1, OffsetBounds};
use crate::{MAX_PARAMS, MotorOffset};
use libloading::os::unix::{Library, RTLD_LOCAL, RTLD_NOW};
use std::io::Write as _;
use std::mem::ManuallyDrop;
use std::os::fd::RawFd;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, PoisonError};

/// The largest library that is loaded, bytes.
const MAX_FILE: u64 = 64 << 20;

/// A loaded library of a `motor-offset` stage. It stays loaded for as long
/// as the process runs.
#[derive(Debug, Clone, Copy)]
pub struct StageLibrary {
    create: abi::Create,
    bounds: abi::Bounds,
    eval: abi::Eval,
    destroy: abi::Destroy,
}

/// Which file, in which state.
type FileId = [i128; 5];

/// Every library loaded so far, or why it is not used: a file that has not
/// changed is not loaded again.
static LOADED: Mutex<Vec<(FileId, Result<StageLibrary, String>)>> = Mutex::new(Vec::new());

impl StageLibrary {
    /// Load the library at `path`, or find it if it is loaded and its file
    /// has not changed. The error says what is wrong with it, without the
    /// path.
    pub fn load(path: &Path) -> Result<Self, String> {
        if !cfg!(target_os = "linux") {
            return Err("plugins run on Linux only".into());
        }
        let id = |m: &std::fs::Metadata| -> FileId {
            let ns = |s: i64, n: i64| i128::from(s) * 1_000_000_000 + i128::from(n);
            [
                m.dev().into(),
                m.ino().into(),
                m.len().into(),
                ns(m.mtime(), m.mtime_nsec()),
                ns(m.ctime(), m.ctime_nsec()),
            ]
        };
        let look = || std::fs::metadata(path).map_err(|e| e.to_string());
        let before = look()?;
        if !before.is_file() {
            return Err("not a file".into());
        }
        if before.len() > MAX_FILE {
            return Err(format!("larger than {} MiB", MAX_FILE >> 20));
        }
        let mut loaded = LOADED.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, l)) = loaded.iter().find(|(i, _)| *i == id(&before)) {
            return l.clone();
        }
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        if id(&look()?) != id(&before) {
            return Err("it is being written: try again".into());
        }
        whole(&bytes)?;
        let l = Self::load_bytes(&bytes)?;
        loaded.push((id(&before), l.clone()));
        l
    }

    /// The outer error: it is not loaded, nothing of it is kept, and another
    /// try may work (a library that it needs was missing). The inner one: it
    /// is loaded and no use.
    fn load_bytes(bytes: &[u8]) -> Result<Result<Self, String>, String> {
        // Closed only if it is not loaded: the linker knows a library by this
        // path, and a number used again would name the old one.
        let fd = memory_file()?;
        let copy = format!("/proc/self/fd/{fd}");
        let lib = Self::open(&copy, bytes).inspect_err(|_| {
            let _ = nix::unistd::close(fd);
        })?;
        Ok(Self::functions(&lib))
    }

    /// Fill the memory file `copy` with `bytes` and load it.
    fn open(copy: &str, bytes: &[u8]) -> Result<ManuallyDrop<Library>, String> {
        std::fs::OpenOptions::new()
            .write(true)
            .open(copy)
            .and_then(|mut f| f.write_all(bytes))
            .map_err(|e| format!("no memory file for it: {e}"))?;
        // The linker's texts begin with the name of the copy.
        let text = |e: libloading::Error| {
            let e = e.to_string();
            e.strip_prefix(&format!("{copy}: "))
                .unwrap_or(&e)
                .to_string()
        };
        // Everything it needs is looked up now: a symbol that is missing is
        // an error here, not a crash at its first use.
        // SAFETY: running the library's constructors is what loading a
        // plugin's stage means; the user trusts it (the module's text).
        let lib = unsafe { Library::open(Some(copy), RTLD_NOW | RTLD_LOCAL) }.map_err(text)?;
        Ok(ManuallyDrop::new(lib))
    }

    /// What `lib`, which is never unloaded, exports.
    fn functions(lib: &ManuallyDrop<Library>) -> Result<Self, String> {
        type Get = unsafe extern "C" fn() -> *const MotorOffsetV1;
        // SAFETY: the symbol's name carries its type.
        let get = unsafe { lib.get::<Get>(abi::SYMBOL.as_bytes()) }.map_err(|_| {
            format!(
                "it is no motor-offset stage: it does not export `{}`",
                abi::SYMBOL
            )
        })?;
        // SAFETY: the function takes nothing and returns the library's
        // table, which stays, as the library is never unloaded.
        unsafe { Self::from_table(get()) }
    }

    /// The functions of a table.
    ///
    /// # Safety
    ///
    /// `table` is null, or points to a [`MotorOffsetV1`] (or, if its first
    /// field is not [`abi::ABI`], to that field at least). Its functions keep
    /// to the contract in [`crate::abi`] and stay callable for ever.
    pub unsafe fn from_table(table: *const MotorOffsetV1) -> Result<Self, String> {
        if table.is_null() || !table.is_aligned() {
            return Err("it returns no table of functions".into());
        }
        // SAFETY: not null and aligned; the first field is there in every
        // version of the ABI.
        let v = unsafe { (&raw const (*table).abi).read() };
        if v != abi::ABI {
            return Err(format!(
                "it was built for stage ABI {v}, this daemon has {}: build it with this version's \
                 kiseki-stage",
                abi::ABI
            ));
        }
        let same = |what: &str, theirs: u32, ours: usize| {
            if theirs as usize == ours {
                return Ok(());
            }
            Err(format!(
                "its {what} has {theirs} bytes, this daemon's {ours}: build it with this version's \
                 kiseki-stage"
            ))
        };
        // SAFETY: as above; `size` follows `abi` in every table of this ABI.
        let size = unsafe { (&raw const (*table).size).read() };
        same("table", size, size_of::<MotorOffsetV1>())?;
        // SAFETY: it says that it has the size of the whole struct.
        let t = unsafe { table.read() };
        same("OffsetBounds", t.bounds_size, size_of::<OffsetBounds>())?;
        same("ErrBuf", t.err_size, size_of::<ErrBuf>())?;
        let missing = |what: &str| format!("its table has no function `{what}`");
        Ok(Self {
            create: t.create.ok_or_else(|| missing("create"))?,
            bounds: t.bounds.ok_or_else(|| missing("bounds"))?,
            eval: t.eval.ok_or_else(|| missing("eval"))?,
            destroy: t.destroy.ok_or_else(|| missing("destroy"))?,
        })
    }

    /// An instance made from `params`; the error is the stage's own text.
    pub fn create(&self, params: &[u8]) -> Result<Arc<dyn MotorOffset>, String> {
        if params.len() > MAX_PARAMS {
            return Err(format!(
                "{} bytes of parameters, at most {MAX_PARAMS}",
                params.len()
            ));
        }
        let mut err = ErrBuf::default();
        // SAFETY: the pointers are of a slice and of a buffer that live
        // through the call.
        let p = unsafe { (self.create)(params.as_ptr(), params.len(), &raw mut err) };
        let instance = NonNull::new(p).ok_or_else(|| err.get())?;
        Ok(Arc::new(Foreign {
            lib: *self,
            instance,
        }))
    }
}

/// An empty file in anonymous memory.
#[cfg(target_os = "linux")]
fn memory_file() -> Result<RawFd, String> {
    use nix::sys::memfd::{MemFdCreateFlag, memfd_create};
    memfd_create(c"kiseki-stage", MemFdCreateFlag::MFD_CLOEXEC)
        .map_err(|e| format!("no memory file for it: {e}"))
}

/// Not reached: [`StageLibrary::load`] has refused.
#[cfg(not(target_os = "linux"))]
fn memory_file() -> Result<RawFd, String> {
    Err("plugins run on Linux only".into())
}

/// An instance of a library.
struct Foreign {
    lib: StageLibrary,
    /// From `lib.create`, until the drop.
    instance: NonNull<Instance>,
}

// SAFETY: the ABI lets an instance be used and destroyed on any thread
// (`MotorOffsetV1::create`); the export macro has it from `MotorOffset: Send`.
unsafe impl Send for Foreign {}
// SAFETY: likewise by several threads at once, from `MotorOffset: Sync`.
unsafe impl Sync for Foreign {}

/// A stage's failure, on its way to the machine, which catches it
/// (`kiseki_machine::contain`) as it does a panic of a stage of its own.
/// Not a panic of the daemon's: no hook runs.
fn failed(err: &ErrBuf) -> ! {
    std::panic::resume_unwind(Box::new(err.get()))
}

impl MotorOffset for Foreign {
    fn bounds(&self) -> OffsetBounds {
        let mut b = OffsetBounds::new(0.0, 0.0, &[]);
        let mut err = ErrBuf::default();
        // SAFETY: the instance is alive; the others are locals. Every bit
        // pattern is a value of `OffsetBounds`.
        let r = unsafe { (self.lib.bounds)(self.instance.as_ptr(), &raw mut b, &raw mut err) };
        if r != abi::OK {
            failed(&err);
        }
        b
    }

    fn uses_position(&self) -> bool {
        self.bounds().uses_position()
    }

    fn eval(&self, motor: u32, controls: &[f64], pos: &[f64], vel: &[f64], out: &mut [f64]) {
        let mut err = ErrBuf::default();
        let n = out.len();
        if pos.len() != n || vel.len() != n {
            err.set("called with arrays of different lengths");
            failed(&err);
        }
        // SAFETY: the instance is alive; the pointers are of slices of the
        // lengths given, `out` is borrowed alone.
        let r = unsafe {
            (self.lib.eval)(
                self.instance.as_ptr(),
                motor,
                controls.as_ptr(),
                controls.len(),
                n,
                pos.as_ptr(),
                vel.as_ptr(),
                out.as_mut_ptr(),
                &raw mut err,
            )
        };
        if r != abi::OK {
            failed(&err);
        }
    }
}

impl Drop for Foreign {
    fn drop(&mut self) {
        // SAFETY: the instance is from `create` and nobody has it any more.
        unsafe { (self.lib.destroy)(self.instance.as_ptr()) };
    }
}

/// Whether `file` is an ELF file with its end there. The linker maps what
/// the headers promise, and a part that is missing would be a SIGBUS when it
/// is touched. The section headers come last in what linkers write.
fn whole(file: &[u8]) -> Result<(), String> {
    let int = |at: usize, n: usize| -> Option<u64> {
        let b = file.get(at..at + n)?;
        Some(b.iter().rev().fold(0, |v, b| v << 8 | u64::from(*b)))
    };
    if file.get(..4) != Some(b"\x7fELF") {
        return Err("it is no shared library (no ELF file)".into());
    }
    let wide = file.get(4) == Some(&2);
    let end = (|| {
        let (at, size, count) = if wide {
            (int(0x28, 8)?, int(0x3a, 2)?, int(0x3c, 2)?)
        } else {
            (int(0x20, 4)?, int(0x2e, 2)?, int(0x30, 2)?)
        };
        at.checked_add(size * count)
    })();
    match end {
        Some(end) if end <= file.len() as u64 => Ok(()),
        _ => Err("the file is not complete".into()),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::{Band, FromParams, export};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static ALIVE: AtomicUsize = AtomicUsize::new(0);

    /// Its text says where it panics.
    struct Text(String);

    impl Drop for Text {
        fn drop(&mut self) {
            ALIVE.fetch_sub(1, Ordering::SeqCst);
            assert!(self.0 != "drop", "in the drop");
        }
    }

    impl MotorOffset for Text {
        fn bounds(&self) -> OffsetBounds {
            assert!(self.0 != "bounds", "in bounds");
            let b = Band {
                max_speed: 2.0,
                ripple: 3.0,
            };
            OffsetBounds::new(self.0.len() as f64, 7.0, &[b])
        }
        fn uses_position(&self) -> bool {
            self.0 != "free"
        }
        fn eval(&self, motor: u32, controls: &[f64], pos: &[f64], vel: &[f64], out: &mut [f64]) {
            if self.0 == "eval" {
                // Of no size: `export` never frees such a payload, and Miri
                // would call that a leak.
                std::panic::panic_any(());
            }
            let c: f64 = controls.iter().sum();
            for ((o, p), v) in out.iter_mut().zip(pos).zip(vel) {
                *o = f64::from(motor) + c + p * v;
            }
        }
    }

    impl FromParams for Text {
        fn from_params(params: &[u8]) -> Result<Self, String> {
            let t = std::str::from_utf8(params).map_err(|e| e.to_string())?;
            assert!(t != "create", "in {t}");
            if t.starts_with("no") {
                return Err(t.repeat(400));
            }
            ALIVE.fetch_add(1, Ordering::SeqCst);
            Ok(Self(t.into()))
        }
    }

    static TABLE: MotorOffsetV1 = export::table::<Text>();

    fn load(t: *const MotorOffsetV1) -> Result<StageLibrary, String> {
        // SAFETY: a table of `export`, or one of these tests' changes to it.
        unsafe { StageLibrary::from_table(t) }
    }

    fn text(r: Result<(), Box<dyn std::any::Any + Send>>) -> String {
        *r.unwrap_err().downcast::<String>().unwrap()
    }

    /// Both sides of the ABI against each other; one test, for `ALIVE`.
    #[test]
    fn table_instances_work_and_fail_as_they_say() {
        let l = load(&raw const TABLE).unwrap();
        let s = l.create(b"four").unwrap();
        assert_eq!(s.bounds().max_offset, 4.0);
        assert_eq!(s.bounds().bands()[0].ripple, 3.0);
        assert_eq!((s.bounds().flags, s.uses_position()), (0, true));
        let free = l.create(b"free").unwrap();
        assert_eq!(free.bounds().flags, abi::NO_POSITION);
        assert!(!free.uses_position());
        assert_eq!(crate::declared(free.as_ref()), free.bounds());
        drop(free);
        let mut out = [0.0; 2];
        s.eval(1, &[10.0, 20.0], &[1.0, 2.0], &[3.0, 4.0], &mut out);
        assert_eq!(out, [34.0, 39.0]);
        // No values and no controls: no null pointer.
        s.eval(1, &[], &[], &[], &mut []);
        let short = catch_unwind(AssertUnwindSafe(|| {
            s.eval(1, &[], &[1.0], &[1.0], &mut out);
        }));
        assert!(text(short).contains("different lengths"));
        // Used and dropped on another thread.
        #[allow(clippy::disallowed_methods)]
        std::thread::spawn(move || assert_eq!(s.bounds().max_offset, 4.0))
            .join()
            .unwrap();
        assert_eq!(ALIVE.load(Ordering::SeqCst), 0);

        // An empty block is parameters too.
        drop(l.create(&[]).unwrap());
        let e = |p: &[u8]| l.create(p).err().unwrap();
        // Cut to what fits, in the middle of no character.
        let long = e("noé".as_bytes());
        assert!(long.starts_with("noénoé") && long.len() > 1000, "{long}");
        assert!(!long.contains('\u{fffd}') && long.len() <= abi::ERR_TEXT);
        assert_eq!(e(b"create"), "panic: in create");
        assert!(e(&vec![b'x'; MAX_PARAMS + 1]).contains("at most 1048576"));
        let s = l.create(b"bounds").unwrap();
        let r = catch_unwind(AssertUnwindSafe(|| {
            s.bounds();
        }));
        assert_eq!(text(r), "panic: in bounds");
        let s = l.create(b"eval").unwrap();
        let r = catch_unwind(AssertUnwindSafe(|| {
            s.eval(0, &[], &[0.0; 2], &[0.0; 2], &mut out);
        }));
        assert_eq!(text(r), "panic: of no text");
        drop(l.create(b"drop").unwrap());
    }

    #[test]
    fn table_of_another_version_is_refused() {
        let e = |change: fn(&mut MotorOffsetV1)| {
            let mut t = TABLE;
            change(&mut t);
            load(&raw const t).unwrap_err()
        };
        assert!(e(|t| t.abi = 7).contains("built for stage ABI 7, this daemon has 1"));
        assert!(e(|t| t.size += 8).contains("its table has"));
        assert!(e(|t| t.bounds_size = 40).contains("its OffsetBounds has 40 bytes"));
        assert!(e(|t| t.err_size = 40).contains("its ErrBuf has 40 bytes"));
        assert!(e(|t| t.eval = None).contains("no function `eval`"));
        assert!(load(std::ptr::null()).unwrap_err().contains("no table"));
        // Another ABI need not have more than its number.
        let v = [9_u32, 0];
        #[repr(align(8))]
        struct Aligned([u32; 2]);
        let v = Aligned(v);
        let e = load((&raw const v.0).cast()).unwrap_err();
        assert!(e.contains("stage ABI 9"), "{e}");
    }

    #[test]
    fn table_texts_of_a_library_are_read_within_bounds() {
        let mut e = ErrBuf::default();
        assert_eq!(e.get(), "it gave no reason");
        e.set("why");
        assert_eq!(e.get(), "why");
        e.len = u32::MAX;
        assert_eq!(e.get().len(), abi::ERR_TEXT);
        e.text = [0xff; abi::ERR_TEXT];
        assert!(e.get().starts_with('\u{fffd}'));
    }
}
