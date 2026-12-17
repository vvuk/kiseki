// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Where a `based-on` base is looked for: the caller's board search path
//! first, then beside the file that names it (crate docs, "Bases").

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use std::sync::atomic::{AtomicU32, Ordering};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A fresh scratch directory with subdirectories, each holding the given
/// `(file name, text)` pairs: `[("a", &[("x.board.kdl", "...")])]`.
fn tree(dirs: &[(&str, &[(&str, &str)])]) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!(
        "kiseki-board-bases-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    for (sub, files) in dirs {
        let s = d.join(sub);
        std::fs::create_dir_all(&s).unwrap();
        for (name, text) in *files {
            std::fs::write(s.join(name), text).unwrap();
        }
    }
    d
}

fn has(errs: &[Diagnostic], needle: &str) -> bool {
    errs.iter().any(|d| d.message.contains(needle))
}

const SKR: &str = "btt-skr-mini-e3-v3.0";

fn skr_text() -> String {
    std::fs::read_to_string(repo().join(format!("configs/boards/{SKR}{FILE_SUFFIX}"))).unwrap()
}

/// A base board: the shipped SKR Mini with its name changed to `name`.
fn skr_named(name: &str) -> String {
    let t = skr_text();
    let r = t.replace(
        "name \"BigTreeTech SKR Mini E3 V3.0\"",
        &format!("name \"{name}\""),
    );
    assert_ne!(r, t, "the shipped board's name changed: update this test");
    r
}

/// A board of the user's based on the shipped SKR Mini.
const MINE: &str =
    "format-version 1\nbased-on \"btt-skr-mini-e3-v3.0\"\nboard { name \"mine\"; }\n";

fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap()
}

/// A board of the user's, alone in its directory, finds a shipped base
/// through the search path, and loads to the same board (the same hash)
/// as the same file kept beside the shipped base.
#[test]
fn a_base_is_found_through_the_search_path() {
    let shipped = repo().join("configs/boards");
    let d = tree(&[
        ("user", &[("mine.board.kdl", MINE)]),
        (
            "together",
            &[
                ("mine.board.kdl", MINE),
                (&format!("{SKR}{FILE_SUFFIX}"), &skr_text()),
            ],
        ),
    ]);
    let mine = d.join("user/mine.board.kdl");
    // With no search path, only beside: not found, and the message names
    // where it looked.
    let e = Board::load(&mine).unwrap_err().0;
    assert!(has(&e, &format!("base board `{SKR}` not found")), "{e:?}");
    assert!(has(&e, &d.join("user").display().to_string()), "{e:?}");
    // Through the search path.
    let b = Board::load_with_search_path(&mine, std::slice::from_ref(&shipped)).unwrap();
    assert_eq!(b.info.name, "mine");
    assert_eq!(b.bases.len(), 1);
    assert_eq!(b.bases[0].id, SKR);
    assert_eq!(
        canon(&b.bases[0].file),
        canon(&shipped.join(format!("{SKR}{FILE_SUFFIX}")))
    );
    assert!(!b.bases[0].beside());
    assert!(b.bases[0].shadowed.is_empty());
    assert!(
        b.warnings
            .iter()
            .all(|w| !w.message.contains("also exists")),
        "{:?}",
        b.warnings
    );
    // The same content beside the base: the same hash.
    let together = Board::load(d.join("together/mine.board.kdl")).unwrap();
    assert_eq!(b.hash(), together.hash());
    assert!(together.bases[0].beside());
    // The files read, in chain order.
    let files = Board::files_with_search_path(&mine, std::slice::from_ref(&shipped)).unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(canon(&files[1]), canon(&b.bases[0].file));
    let _ = std::fs::remove_dir_all(d);
}

/// The search path comes before the file's own directory: a base of the
/// same id earlier in the search path overrides the one beside the board,
/// with a warning naming both.
#[test]
fn the_search_path_overrides_the_base_beside() {
    let skr_file = format!("{SKR}{FILE_SUFFIX}");
    let d = tree(&[
        ("over", &[(&skr_file, &skr_named("Override"))]),
        (
            "lib",
            &[
                (
                    "mine.board.kdl",
                    "format-version 1\nbased-on \"btt-skr-mini-e3-v3.0\"\n",
                ),
                (&skr_file, &skr_named("Beside")),
            ],
        ),
    ]);
    let mine = d.join("lib/mine.board.kdl");
    let beside = Board::load(&mine).unwrap();
    assert_eq!(beside.info.name, "Beside");
    let b = Board::load_with_search_path(&mine, &[d.join("over")]).unwrap();
    assert_eq!(b.info.name, "Override");
    assert_ne!(b.hash(), beside.hash());
    assert_eq!(
        canon(&b.bases[0].file),
        canon(&d.join("over").join(&skr_file))
    );
    assert_eq!(b.bases[0].shadowed.len(), 1);
    assert_eq!(
        canon(&b.bases[0].shadowed[0]),
        canon(&d.join("lib").join(&skr_file))
    );
    let w: Vec<&Diagnostic> = b
        .warnings
        .iter()
        .filter(|w| w.message.contains("also exists"))
        .collect();
    assert_eq!(w.len(), 1, "{:?}", b.warnings);
    assert!(
        w[0].message
            .contains(&format!("base board `{SKR}` also exists in")),
        "{w:?}"
    );
    assert!(w[0].file.ends_with("mine.board.kdl"));
    assert_eq!(w[0].location.unwrap().0, 2);
    // The directory of the board itself in the search path, before the
    // override: then the one beside it wins again.
    let b2 = Board::load_with_search_path(&mine, &[d.join("lib"), d.join("over")]).unwrap();
    assert_eq!(b2.info.name, "Beside");
    assert_eq!(b2.hash(), beside.hash());
    let _ = std::fs::remove_dir_all(d);
}

/// An override of a shipped board may be based on the id it overrides: it
/// builds on the next file of that id in the search. A board based on the
/// override is a chain of three files; the hash is the one of the same
/// content in one file.
#[test]
fn an_override_builds_on_the_board_it_overrides() {
    let shipped = repo().join("configs/boards");
    let skr_file = format!("{SKR}{FILE_SUFFIX}");
    let over =
        "format-version 1\nbased-on \"btt-skr-mini-e3-v3.0\"\nboard { name \"Override\"; }\n";
    let d = tree(&[(
        "user",
        &[
            (&skr_file, over),
            (
                "mine.board.kdl",
                "format-version 1\nbased-on \"btt-skr-mini-e3-v3.0\"\nboard { revision \"9\"; }\n",
            ),
        ],
    )]);
    let search = vec![d.join("user"), shipped.clone()];
    // The override itself: its own id next down the path.
    let o = Board::load_with_search_path(d.join("user").join(&skr_file), &search).unwrap();
    assert_eq!(o.id, SKR);
    assert_eq!(o.info.name, "Override");
    assert_eq!(canon(&o.bases[0].file), canon(&shipped.join(&skr_file)));
    // With no search path (its own directory only) it is a cycle.
    let e = Board::load(d.join("user").join(&skr_file)).unwrap_err().0;
    assert!(
        has(&e, &format!("`based-on` cycle: {SKR} -> {SKR}")),
        "{e:?}"
    );
    assert!(
        e[0].help
            .as_deref()
            .unwrap_or("")
            .contains("later in the board search"),
        "{e:?}"
    );
    // A board on the override: mine -> user/skr -> shipped/skr.
    let m = Board::load_with_search_path(d.join("user/mine.board.kdl"), &search).unwrap();
    assert_eq!(m.info.name, "Override");
    assert_eq!(m.info.revision, "9");
    assert_eq!(m.bases.len(), 2);
    assert_eq!(
        canon(&m.bases[0].file),
        canon(&d.join("user").join(&skr_file))
    );
    assert!(m.bases[0].beside());
    // The override hides the shipped file for `mine`: a warning.
    assert_eq!(m.bases[0].shadowed.len(), 1);
    assert!(
        m.warnings.iter().any(|w| w.message.contains("also exists")),
        "{:?}",
        m.warnings
    );
    assert_eq!(canon(&m.bases[1].file), canon(&shipped.join(&skr_file)));
    assert!(m.bases[1].shadowed.is_empty());
    // Flattened, it is one file with the same hash.
    let text = Board::effective_with_search_path(d.join("user/mine.board.kdl"), &search).unwrap();
    assert!(!text.contains("\nbased-on "), "{text}");
    let flat = tree(&[("f", &[("mine.board.kdl", &text)])]);
    let f = Board::load(flat.join("f/mine.board.kdl")).unwrap();
    assert_eq!(f.hash(), m.hash());
    let _ = std::fs::remove_dir_all(flat);
    let _ = std::fs::remove_dir_all(d);
}

/// Cycles: two boards based on each other are a cycle unless another
/// file of the first id comes later in the search, which then ends it.
#[test]
fn cycles_through_the_search_path() {
    let skr = skr_text();
    let a = "format-version 1\nbased-on \"b\"\n";
    let b = "format-version 1\nbased-on \"a\"\n";
    let d = tree(&[
        ("one", &[("a.board.kdl", a), ("b.board.kdl", b)]),
        ("two", &[("a.board.kdl", &skr)]),
    ]);
    let e = Board::load_with_search_path(d.join("one/a.board.kdl"), &[d.join("one")])
        .unwrap_err()
        .0;
    assert!(has(&e, "`based-on` cycle: a -> b -> a"), "{e:?}");
    // two/a.board.kdl later in the search: a -> b -> two/a.
    let ok =
        Board::load_with_search_path(d.join("one/a.board.kdl"), &[d.join("one"), d.join("two")])
            .unwrap();
    assert_eq!(ok.id, "a");
    assert_eq!(ok.bases.len(), 2);
    assert_eq!(canon(&ok.bases[1].file), canon(&d.join("two/a.board.kdl")));
    let _ = std::fs::remove_dir_all(d);
}

/// The not-found message names the search path, then the directory
/// beside, each once.
#[test]
fn a_missing_base_names_every_place_looked() {
    let d = tree(&[
        ("a", &[]),
        (
            "b",
            &[("x.board.kdl", "format-version 1\nbased-on \"nope\"\n")],
        ),
    ]);
    let e = Board::load_with_search_path(d.join("b/x.board.kdl"), &[d.join("a"), d.join("b")])
        .unwrap_err()
        .0;
    let want = format!(
        "base board `nope` not found (looked for nope.board.kdl in {}, {})",
        d.join("a").display(),
        d.join("b").display()
    );
    assert!(has(&e, &want), "{e:?}");
    let _ = std::fs::remove_dir_all(d);
}

/// A draft (an override of the Setup page) counts as a file in the search.
#[test]
fn a_draft_base_counts_in_the_search() {
    let d = tree(&[("user", &[]), ("lib", &[])]);
    let mut ov = kiseki_kdl::Overrides::new();
    ov.insert(&d.join("user/mine.board.kdl"), MINE);
    ov.insert(
        &d.join("lib").join(format!("{SKR}{FILE_SUFFIX}")),
        skr_named("Draft").as_str(),
    );
    let b =
        Board::load_with_overrides(d.join("user/mine.board.kdl"), &[d.join("lib")], &ov).unwrap();
    assert_eq!(b.info.name, "mine");
    assert_eq!(
        b.bases[0].file,
        d.join("lib").join(format!("{SKR}{FILE_SUFFIX}"))
    );
    let _ = std::fs::remove_dir_all(d);
}

/// Every board file of the tree hashes the same whatever search path it is
/// loaded with when nothing overrides its bases: with none, with its own
/// directory, and with every board directory of the tree in front.
#[test]
fn shipped_board_hashes_do_not_depend_on_the_search_path() {
    let dirs = [
        repo().join("configs/boards"),
        repo().join("configs/sim"),
        repo().join("fw/test-configs/boards"),
    ];
    let mut n = 0;
    for dir in &dirs {
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.to_string_lossy().ends_with(FILE_SUFFIX))
            .collect();
        files.sort();
        for f in files {
            let Ok(plain) = Board::load(&f) else { continue };
            let own = Board::load_with_search_path(&f, std::slice::from_ref(dir)).unwrap();
            let all = Board::load_with_search_path(&f, &dirs).unwrap();
            assert_eq!(plain.hash(), own.hash(), "{}", f.display());
            assert_eq!(plain.hash(), all.hash(), "{}", f.display());
            for b in plain.bases.iter().chain(&all.bases) {
                assert!(
                    b.beside() && b.shadowed.is_empty(),
                    "{}: {b:?}",
                    f.display()
                );
            }
            n += 1;
        }
    }
    assert!(n >= 20, "{n} board files");
}

/// A directory reached under two spellings (`user/../user`, a symlink to
/// it) is one place: the base in it is listed once, so no "also exists"
/// warning and nothing shadowed.
#[test]
fn one_directory_under_two_spellings_is_one_candidate() {
    let d = tree(&[(
        "user",
        &[
            ("mine.board.kdl", MINE),
            (&format!("{SKR}{FILE_SUFFIX}"), &skr_text()),
        ],
    )]);
    let mut spellings = vec![d.join("user/../user")];
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(d.join("user"), d.join("link")).unwrap();
        spellings.push(d.join("link"));
    }
    for s in spellings {
        let b =
            Board::load_with_search_path(d.join("user/mine.board.kdl"), std::slice::from_ref(&s))
                .unwrap();
        assert!(b.warnings.is_empty(), "{}: {:?}", s.display(), b.warnings);
        assert!(b.bases[0].shadowed.is_empty(), "{}", s.display());
    }
    let _ = std::fs::remove_dir_all(d);
}

/// A chain of `n` files, `c0` a full board and `c<i>` based on `c<i-1>`,
/// in one directory; the path of the last.
fn chain(n: usize) -> (PathBuf, PathBuf) {
    let d = tree(&[("c", &[("c0.board.kdl", &skr_text())])]);
    for i in 1..=n {
        std::fs::write(
            d.join(format!("c/c{i}.board.kdl")),
            format!("format-version 1\nbased-on \"c{}\"\n", i - 1),
        )
        .unwrap();
    }
    let last = d.join(format!("c/c{n}.board.kdl"));
    (d, last)
}

/// A chain of `MAX_BASED_ON_DEPTH` bases loads; one more is an error naming
/// the limit, with and without a search path and in `effective`.
#[test]
fn a_chain_at_the_limit_loads_and_one_over_does_not() {
    let (d, at) = chain(MAX_BASED_ON_DEPTH);
    let b = Board::load(&at).unwrap();
    assert_eq!(b.bases.len(), MAX_BASED_ON_DEPTH);
    let (d2, over) = chain(MAX_BASED_ON_DEPTH + 1);
    for r in [
        Board::load(&over).map(|_| ()),
        Board::load_with_search_path(&over, &[d2.join("c")]).map(|_| ()),
        Board::effective_with_search_path(&over, &[]).map(|_| ()),
    ] {
        let e = r.unwrap_err();
        assert!(
            has(
                &e.0,
                &format!("chain too long: more than {MAX_BASED_ON_DEPTH} bases")
            ),
            "{e}"
        );
    }
    let _ = std::fs::remove_dir_all(d);
    let _ = std::fs::remove_dir_all(d2);
}

/// A chain of 1000 files is refused at the limit, on a thread with a
/// small stack, not recursed through.
#[test]
#[allow(clippy::disallowed_methods)] // a plain thread: the stack size is the point
fn a_very_long_chain_is_refused_without_overflowing() {
    let (d, last) = chain(1000);
    let l = last.clone();
    let r = std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || Board::load(&l).map(|_| ()))
        .unwrap()
        .join()
        .unwrap();
    assert!(has(&r.unwrap_err().0, "chain too long"));
    let _ = std::fs::remove_dir_all(d);
}

/// The limit leaves room: no shipped board has more than half of it.
#[test]
fn shipped_chains_are_well_inside_the_limit() {
    let mut deepest = 0;
    for dir in ["configs/boards", "configs/sim", "fw/test-configs/boards"] {
        for e in std::fs::read_dir(repo().join(dir)).unwrap() {
            let p = e.unwrap().path();
            if p.to_string_lossy().ends_with(FILE_SUFFIX)
                && let Ok(b) = Board::load(&p)
            {
                deepest = deepest.max(b.bases.len());
            }
        }
    }
    assert!((1..=MAX_BASED_ON_DEPTH / 2).contains(&deepest), "{deepest}");
}
