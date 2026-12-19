// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The sweep tier's lines for this crate (`.config/sweep-tier.txt`) are
//! honest: a sweep binary runs at a landing only when its crate or one
//! of its declared inputs changed, so what it reads must be among them.
//!
//! Checked by reading the sources, so a heuristic, not a proof:
//! - every `kiseki_*` crate a sweep binary (and the modules it includes)
//!   names is this crate or a declared input;
//! - every input crate's own workspace dependencies are inputs too, and
//!   every sweep declares the library's dependencies that any sweep
//!   declares (each sweep runs the library);
//! - every file a sweep reads from another crate (a `"../"` path joined to
//!   `CARGO_MANIFEST_DIR`) is under a declared path input;
//! - the library reaches the crates it depends on that are not inputs
//!   (`kiseki-cli`, `kiseki-tui`, `kiseki-httpd`) only from the modules
//!   in `OUTSIDE_USERS`, and neither a sweep nor any other library module
//!   (a sweep may reach any of them) names one of the items those
//!   modules reach them through;
//! - every sweep in the table is a test target of this crate.
//!
//! What it does not see (a later change relying on one of these needs
//! the check extended first):
//! - a file read whose path is not a `"../` string literal in a sweep's
//!   source: `.join("..")`, `concat!` with `env!`, a path built from a
//!   constant or from the repository root;
//! - code that reaches an outside crate other than by naming one of the
//!   listed items (a trait method, a function pointer handed in, a
//!   re-export under another name);
//! - `//` inside a string literal: the rest of that line is taken as a
//!   comment and not scanned;
//! - modules declared with `#[path]` in the library (`src/` is scanned
//!   recursively, by file, not by module tree).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const PACKAGE: &str = "kiseki-gui";

/// A library module that uses a workspace crate outside the sweeps'
/// inputs.
struct Outside {
    file: &'static str,
    /// The items through which that code is reached: a sweep naming one
    /// would run code of a crate it does not declare.
    items: &'static [&'static str],
    /// The part of the module the sweeps do use (from the first marker to
    /// the second): it names nothing imported from those crates.
    used: Option<(&'static str, &'static str)>,
    /// When not empty, every line naming such a crate holds one of these.
    lines: &'static [&'static str],
}

const OUTSIDE_USERS: &[Outside] = &[
    // The daemon session (kiseki-cli's Conn, kiseki-tui's Background);
    // the sweeps use its request queue.
    Outside {
        file: "session.rs",
        items: &["Session::new", "socket_connect"],
        used: Some(("pub struct Requests", "pub struct Session")),
        lines: &[],
    },
    // The touch thread and the emergency stop's line (kiseki-tui's
    // StopLine, kiseki-cli's transports); the sweeps use the touch queue.
    Outside {
        file: "touch.rs",
        items: &["TouchCore", "touch::run", "socket_connector", "LightOut"],
        used: Some(("pub enum ToTouch", "pub enum Out")),
        lines: &[],
    },
    // Start-up: the stop line, the devices.
    Outside {
        file: "start.rs",
        items: &["start::"],
        used: None,
        lines: &[],
    },
    // The preview server (kiseki-httpd).
    Outside {
        file: "preview.rs",
        items: &["preview::"],
        used: None,
        lines: &[],
    },
    // The settings file read (kiseki-tui's bounded read) and its limit.
    Outside {
        file: "settings.rs",
        items: &["st::load", "settings::load", "MAX_BYTES"],
        used: None,
        lines: &["MAX_BYTES", "settings::read", "settings::Read"],
    },
];

/// A library module (not in `OUTSIDE_USERS`) that names a guarded item
/// without running the outside code behind it: (file, item, why).
const NAMES_WITHOUT_REACHING: &[(&str, &str, &str)] = &[(
    "backlight.rs",
    "LightOut",
    "implements the touch thread's backlight trait; calls nothing of touch.rs",
)];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The tier's lines of this package: (binary, inputs).
fn entries() -> Vec<(String, Vec<String>)> {
    let text = std::fs::read_to_string(root().join(".config/sweep-tier.txt")).unwrap();
    let mut out = Vec::new();
    for l in text.lines() {
        let l = l.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let mut w = l.split_whitespace();
        let pkg = w.next().unwrap();
        let bin = w.next().unwrap_or_else(|| panic!("`{l}`: no binary"));
        assert_eq!(
            pkg, PACKAGE,
            "`{l}`: a sweep of another package needs its own honesty test, like this one"
        );
        out.push((bin.to_string(), w.map(str::to_string).collect()));
    }
    assert!(!out.is_empty(), "no sweep lines for {PACKAGE}");
    out
}

/// Source without `//` comments (a doc comment naming a crate is not a
/// use of it).
fn code(text: &str) -> String {
    text.lines()
        .map(|l| match l.find("//") {
            Some(i) => &l[..i],
            None => l,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The test binary's file and the files it includes with `#[path]` or
/// `mod x;`.
fn sources(bin: &str) -> Vec<(PathBuf, String)> {
    let tests = crate_dir().join("tests");
    let main = tests.join(format!("{bin}.rs"));
    assert!(main.exists(), "sweep binary {bin}: no {}", main.display());
    let mut todo = vec![main];
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    while let Some(p) = todo.pop() {
        if !seen.insert(p.clone()) {
            continue;
        }
        let text = code(&std::fs::read_to_string(&p).unwrap());
        let dir = p.parent().unwrap().to_path_buf();
        let mut path_attr = None;
        for l in text.lines() {
            let l = l.trim();
            if let Some(rest) = l.strip_prefix("#[path = \"") {
                path_attr = Some(rest.trim_end_matches("\"]").to_string());
                continue;
            }
            if let Some(m) = l
                .strip_prefix("mod ")
                .or_else(|| l.strip_prefix("pub mod "))
                .and_then(|m| m.strip_suffix(';'))
            {
                let file = match path_attr.take() {
                    Some(a) => dir.join(a),
                    None if dir.join(format!("{m}.rs")).exists() => dir.join(format!("{m}.rs")),
                    None => dir.join(m).join("mod.rs"),
                };
                todo.push(file);
            }
        }
        out.push((p, text));
    }
    out
}

/// The `kiseki_*` crates a text names, as package names.
fn crates_named(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = text;
    while let Some(i) = rest.find("kiseki_") {
        let before = rest[..i].chars().next_back();
        let tail = &rest[i..];
        let end = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(tail.len());
        if !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
            out.insert(tail[..end].replace('_', "-"));
        }
        rest = &tail[end..];
    }
    out
}

/// The workspace crates (`kiseki-*`) a manifest's `[dependencies]`,
/// `[build-dependencies]` and `[target.'cfg(..)'.dependencies]` name
/// (not the dev-dependencies: a crate's tests are not run by its
/// dependents).
fn workspace_deps(manifest: &Path) -> BTreeSet<String> {
    let text = std::fs::read_to_string(manifest).unwrap();
    let mut out = BTreeSet::new();
    let mut in_deps = false;
    for l in text.lines() {
        let l = l.trim();
        if l.starts_with('[') {
            in_deps = l == "[dependencies]"
                || l == "[build-dependencies]"
                || (l.starts_with("[target.")
                    && (l.ends_with(".dependencies]") || l.ends_with(".build-dependencies]")));
            continue;
        }
        if in_deps && l.starts_with("kiseki-") {
            out.insert(l.split(['=', '.', ' ']).next().unwrap().to_string());
        }
    }
    out
}

/// The library's source files, recursively, as (path relative to `src/`
/// with `/`, code without comments); not `main.rs`, the binary, which no
/// sweep runs.
fn lib_sources() -> Vec<(String, String)> {
    fn walk(dir: &Path, rel: &str, out: &mut Vec<(String, String)>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().to_string();
            let rel = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            if e.file_type().unwrap().is_dir() {
                walk(&e.path(), &rel, out);
            } else if name.ends_with(".rs") && rel != "main.rs" {
                let text = code(&std::fs::read_to_string(e.path()).unwrap());
                out.push((rel, text));
            }
        }
    }
    let mut out = Vec::new();
    walk(&crate_dir().join("src"), "", &mut out);
    out
}

/// The crate's test targets: `[[test]]` names, and the files in `tests/`
/// (`x.rs`, `x/main.rs`) unless `autotests = false` or a `[[test]]`
/// takes that file under another name.
fn test_targets() -> BTreeSet<String> {
    let text = std::fs::read_to_string(crate_dir().join("Cargo.toml")).unwrap();
    let mut named = BTreeSet::new();
    let mut taken = BTreeSet::new();
    let mut autotests = true;
    let mut in_test = false;
    let value = |l: &str| {
        l.split_once('=')
            .map(|(_, v)| v.trim().trim_matches('"').to_string())
            .unwrap()
    };
    for l in text.lines().map(str::trim) {
        if l.starts_with('[') {
            in_test = l == "[[test]]";
            continue;
        }
        if l.starts_with("autotests") && value(l) == "false" {
            autotests = false;
        }
        if in_test && l.starts_with("name") {
            named.insert(value(l));
        }
        if in_test && l.starts_with("path") {
            taken.insert(value(l));
        }
    }
    let mut out = named;
    if autotests {
        for e in std::fs::read_dir(crate_dir().join("tests"))
            .unwrap()
            .flatten()
        {
            let name = e.file_name().to_string_lossy().to_string();
            let (stem, file) = if e.file_type().unwrap().is_dir() {
                if !e.path().join("main.rs").exists() {
                    continue;
                }
                (name.clone(), format!("tests/{name}/main.rs"))
            } else if let Some(stem) = name.strip_suffix(".rs") {
                (stem.to_string(), format!("tests/{name}"))
            } else {
                continue;
            };
            if !taken.contains(&file) {
                out.insert(stem);
            }
        }
    }
    out
}

fn manifest_of(package: &str) -> PathBuf {
    root().join("crates").join(package).join("Cargo.toml")
}

/// A word occurs in `text` not as part of a longer identifier.
fn names(text: &str, word: &str) -> bool {
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.match_indices(word).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + word.len()..].chars().next();
        !(word.starts_with(ident) && before.is_some_and(ident))
            && !(word.ends_with(ident) && after.is_some_and(ident))
    })
}

#[test]
fn sweep_binaries_are_test_targets() {
    // A name that is no test binary makes nextest refuse the whole filter
    // of every selection that leaves the sweeps out.
    let targets = test_targets();
    for (bin, _) in entries() {
        assert!(
            targets.contains(&bin),
            ".config/sweep-tier.txt names `{PACKAGE} {bin}`, but {PACKAGE} has no test \
             binary `{bin}` (its test targets: {targets:?}): fix the line"
        );
    }
}

#[test]
fn sweep_binaries_name_only_their_declared_input_crates() {
    for (bin, inputs) in entries() {
        for (file, text) in sources(&bin) {
            for c in crates_named(&text) {
                assert!(
                    c == PACKAGE || inputs.contains(&c),
                    "{}: names `{}` (crate {c}), which is not an input of the sweep `{bin}` in \
                     .config/sweep-tier.txt: declare it, or take the binary out of the tier",
                    file.display(),
                    c.replace('-', "_")
                );
            }
        }
    }
}

#[test]
fn sweep_inputs_are_closed_under_their_dependencies() {
    // The library's own dependencies: those some sweep declares are the
    // ones the sweeps' code paths reach (the others are checked by
    // `sweeps_do_not_reach_the_crates_outside_their_inputs`); every
    // sweep runs the library, so every sweep declares all of them.
    let entries = entries();
    let reached: BTreeSet<String> = workspace_deps(&crate_dir().join("Cargo.toml"))
        .into_iter()
        .filter(|d| entries.iter().any(|(_, i)| i.contains(d)))
        .collect();
    for (bin, inputs) in &entries {
        for d in &reached {
            assert!(
                inputs.contains(d),
                "sweep `{bin}`: the library's dependency {d} is an input of other sweeps \
                 but not of this one: declare it"
            );
        }
    }
    for (bin, inputs) in entries {
        for i in inputs.iter().filter(|i| !i.ends_with('/')) {
            let m = manifest_of(i);
            assert!(
                m.exists(),
                "sweep `{bin}`: input {i} is not a crate under crates/"
            );
            for d in workspace_deps(&m) {
                assert!(
                    inputs.contains(&d),
                    "sweep `{bin}`: input {i} depends on {d}, which is not an input: declare it"
                );
            }
        }
    }
}

#[test]
fn sweep_files_from_other_crates_are_declared_inputs() {
    for (bin, inputs) in entries() {
        let paths: Vec<&String> = inputs.iter().filter(|i| i.ends_with('/')).collect();
        for p in &paths {
            assert!(
                root().join(p).is_dir(),
                "sweep `{bin}`: path input {p} is not a directory"
            );
        }
        for (file, text) in sources(&bin) {
            for (i, _) in text.match_indices("\"../") {
                let lit = &text[i + 1..];
                let lit = &lit[..lit.find('"').unwrap()];
                // Relative to crates/kiseki-gui; up to the first `{`.
                let lit = lit.split('{').next().unwrap();
                let mut at: Vec<&str> = vec!["crates", PACKAGE];
                for part in lit.split('/') {
                    match part {
                        ".." => {
                            at.pop();
                        }
                        "" | "." => {}
                        p => at.push(p),
                    }
                }
                let path = at.join("/");
                let declared = path.starts_with(&format!("crates/{PACKAGE}/"))
                    || paths
                        .iter()
                        .any(|p| format!("{path}/").starts_with(p.as_str()));
                // Outside crates/ a change selects every test, except
                // documentation (scripts/affected-filter.sh `is_doc`: `*.md`,
                // `*.txt` outside crates/ fw/ web/ data/ .config/), which
                // selects none: such a file must be declared.
                let doc = path.ends_with(".md")
                    || (path.ends_with(".txt")
                        && !["crates/", "fw/", "web/", "data/", ".config/"]
                            .iter()
                            .any(|d| path.starts_with(d)));
                let ok = declared || !(path.starts_with("crates/") || doc);
                assert!(
                    ok,
                    "{}: reads `{lit}` ({path}), which is not under the sweep `{bin}`'s \
                     inputs in .config/sweep-tier.txt",
                    file.display()
                );
            }
        }
    }
}

#[test]
fn sweeps_do_not_reach_the_crates_outside_their_inputs() {
    let deps = workspace_deps(&crate_dir().join("Cargo.toml"));
    let entries = entries();
    // Crates the library depends on that no sweep declares.
    let outside: BTreeSet<String> = deps
        .iter()
        .filter(|d| !entries.iter().any(|(_, i)| i.contains(d)))
        .cloned()
        .collect();
    assert!(!outside.is_empty());

    // The library reaches them only from the known modules.
    let src = crate_dir().join("src");
    let lib = lib_sources();
    let mut users = BTreeSet::new();
    for (name, text) in &lib {
        let name = name.clone();
        let used: Vec<String> = crates_named(text).intersection(&outside).cloned().collect();
        if !used.is_empty() {
            assert!(
                OUTSIDE_USERS.iter().any(|o| o.file == name),
                "src/{name} uses {used:?}, which no sweep declares: add it to OUTSIDE_USERS \
                 with the items through which it is reached (and check that no sweep uses \
                 them), or declare the crates as inputs in .config/sweep-tier.txt"
            );
            users.insert(name);
        }
    }

    for o in OUTSIDE_USERS.iter().filter(|o| users.contains(o.file)) {
        let text = code(&std::fs::read_to_string(src.join(o.file)).unwrap());
        let is_outside = |l: &str| crates_named(l).intersection(&outside).next().is_some();
        if !o.lines.is_empty() {
            for l in text.lines().filter(|l| is_outside(l)) {
                assert!(
                    o.lines.iter().any(|w| l.contains(w)),
                    "src/{}: `{}` uses a crate no sweep declares beyond what the test allows: \
                     list its item in OUTSIDE_USERS",
                    o.file,
                    l.trim()
                );
            }
        }
        let Some((from, to)) = o.used else { continue };
        // The names `use` lines import from those crates.
        let mut imported: Vec<String> = Vec::new();
        for l in text.lines().map(str::trim) {
            let Some(path) = l.strip_prefix("use ") else {
                continue;
            };
            if !is_outside(path) {
                continue;
            }
            let list = match (path.find('{'), path.rfind('}')) {
                (Some(a), Some(b)) => &path[a + 1..b],
                _ => path.rsplit("::").next().unwrap(),
            };
            imported.extend(
                list.split(',')
                    .map(|s| s.trim().trim_end_matches(';').to_string()),
            );
            // The module named before the list (`client::{..}`).
            let head = path.split("::{").next().unwrap();
            imported.push(
                head.rsplit("::")
                    .next()
                    .unwrap()
                    .trim_end_matches(';')
                    .to_string(),
            );
        }
        imported.retain(|s| !s.is_empty() && s != "self" && !s.starts_with("kiseki_"));
        let a = text
            .find(from)
            .unwrap_or_else(|| panic!("src/{}: no `{from}`", o.file));
        let b = a + text[a..]
            .find(to)
            .unwrap_or_else(|| panic!("src/{}: no `{to}`", o.file));
        for name in &imported {
            assert!(
                !names(&text[a..b], name),
                "src/{}: the part the sweeps use names `{name}`, from a crate no sweep declares",
                o.file
            );
            assert!(
                !is_outside(&text[a..b]),
                "src/{}: the part the sweeps use names a crate no sweep declares",
                o.file
            );
        }
    }

    // No sweep names an item through which the outside code is reached,
    // and no other library module does: the sweeps may reach any of them
    // (view, layout, model, ...).
    let mut scanned: Vec<(String, String)> = lib
        .into_iter()
        .filter(|(name, _)| !OUTSIDE_USERS.iter().any(|o| o.file == name.as_str()))
        .map(|(name, text)| (format!("src/{name}"), text))
        .collect();
    for (bin, _) in &entries {
        for (file, text) in sources(bin) {
            scanned.push((format!("{} (sweep `{bin}`)", file.display()), text));
        }
    }
    for (file, text) in scanned {
        for o in OUTSIDE_USERS.iter().filter(|o| users.contains(o.file)) {
            for item in o.items {
                if NAMES_WITHOUT_REACHING
                    .iter()
                    .any(|(f, i, _)| file == format!("src/{f}") && i == item)
                {
                    continue;
                }
                assert!(
                    !names(&text, item),
                    "{file}: names `{item}`, which runs code of a crate the sweeps do not \
                     declare: move the call to a module the sweeps do not reach (and list \
                     it in OUTSIDE_USERS), or declare the crate as an input of every sweep \
                     in .config/sweep-tier.txt"
                );
            }
        }
    }
}
