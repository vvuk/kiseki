// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//! Loading real shared libraries: the crate's examples, which every build of
//! the workspace's tests makes.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use kiseki_stage::StageLibrary;
use std::path::PathBuf;

fn example(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let file = format!("examples/lib{name}.so");
    exe.ancestors()
        .map(|d| d.join(&file))
        .find(|p| p.is_file())
        .expect("the examples are built with the workspace's tests")
}

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Self {
        let d = std::env::temp_dir().join(format!("kiseki-stage-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_library_runs_on_when_its_file_is_overwritten() {
    let d = Dir::new("over");
    let lib = d.0.join("s.so");
    std::fs::copy(example("test_stage"), &lib).unwrap();
    let first = StageLibrary::load(&lib).unwrap();
    let old = first.create(b"lead 0.001").unwrap();
    let lead = || {
        let mut o = [0.0];
        old.eval(0, &[1.0], &[0.0], &[1000.0], &mut o);
        o[0]
    };
    assert_eq!(lead(), 1.0);
    // The same functions: a file that has not changed is not loaded twice.
    let same = |l: &StageLibrary| format!("{l:?}") == format!("{first:?}");
    assert!(same(&StageLibrary::load(&lib).unwrap()));
    // In place, as `cp` does: the pages of a mapped file would change.
    let bytes = std::fs::read(example("test_stage_no_symbol")).unwrap();
    std::fs::write(&lib, bytes).unwrap();
    assert_eq!(lead(), 1.0);
    // The new content is what a new load finds.
    let e = StageLibrary::load(&lib).unwrap_err();
    assert!(
        e.contains("does not export `kiseki_stage_motor_offset_v1`"),
        "{e}"
    );
    std::fs::copy(example("test_stage"), &lib).unwrap();
    let new = StageLibrary::load(&lib).unwrap();
    assert!(!same(&new));
    assert!(new.create(b"nonsense").is_err());
    assert_eq!(lead(), 1.0);
}

/// A library is loaded once per state of its file, also one that is refused;
/// one that the linker does not take leaves nothing behind. (Counts what this
/// process has open: nextest gives each test its own.)
#[test]
fn nothing_piles_up_when_a_library_is_loaded_again() {
    let d = Dir::new("again");
    let mut other = std::fs::read(example("test_stage")).unwrap();
    other[0x12] = 0x02;
    let foreign = d.0.join("other.so");
    std::fs::write(&foreign, &other).unwrap();
    let open = || std::fs::read_dir("/proc/self/fd").unwrap().count();
    let mapped = || {
        let m = std::fs::read_to_string("/proc/self/maps").unwrap();
        m.lines().filter(|l| l.contains("kiseki-stage")).count()
    };
    for (lib, kept) in [
        (example("test_stage"), 1),
        (example("test_stage_wrong_abi"), 1),
        (example("test_stage_no_symbol"), 1),
        (foreign, 0),
    ] {
        let load = || StageLibrary::load(&lib).map(|_| ());
        let before = open();
        let first = load();
        assert_eq!(open() - before, kept, "{first:?}");
        let maps = mapped();
        for _ in 0..5 {
            assert_eq!(load(), first);
        }
        assert_eq!((open() - before, mapped()), (kept, maps), "{first:?}");
    }
}

#[test]
fn what_is_no_stage_is_refused_with_its_reason() {
    let d = Dir::new("bad");
    let e = |p: PathBuf| StageLibrary::load(&p).unwrap_err();
    assert!(e(example("test_stage_wrong_abi")).contains("built for stage ABI 99"));
    assert!(e(d.0.join("none.so")).contains("No such file"));
    assert_eq!(e(d.0.clone()), "not a file");
    let whole = std::fs::read(example("test_stage")).unwrap();
    let file = |name: &str, bytes: &[u8]| {
        let p = d.0.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    };
    assert!(e(file("text.so", b"#!/bin/sh")).contains("no ELF file"));
    assert!(e(file("empty.so", b"")).contains("no ELF file"));
    for n in [5, 64, whole.len() / 2, whole.len() - 1] {
        assert_eq!(e(file("half.so", &whole[..n])), "the file is not complete");
    }
    // Of another kind of processor: the linker's own words, without the
    // name of the copy.
    let mut other = whole;
    other[0x12] = 0x02;
    let e = e(file("other.so", &other));
    assert!(!e.is_empty() && !e.contains("/proc/self"), "{e}");
}
