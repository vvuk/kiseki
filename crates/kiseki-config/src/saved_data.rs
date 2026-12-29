// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Saved data: `<stem>.saved-data.kdl` beside the top-level config
//! `<stem>.kdl`, loaded as the last layer when it exists, and the one
//! save path every calibration writes its result with (`docs/config.md`,
//! "Saved data"; user decisions 2026-12-15).
//!
//! A result is one **block**: a top-level node of the config (its type,
//! and its name for a named type) holding `depends-on` lines and the
//! result's own children (`eddy-probe "probe" { depends-on ...;
//! calibration { ... } }`). Saving a result replaces the block of the
//! same node with the same result children (their types, `depends-on`
//! aside), keeps everything else in the file as it is (comments, layout,
//! other blocks, a user's own lines), and appends the block when there is
//! none. The file is written atomically.

use kiseki_kdl::kdl::{KdlDocument, KdlNode, KdlValue};
use kiseki_kdl::{ChildKind, Ctx, MergeRules};
use std::path::{Path, PathBuf};

/// The saved-data file of the top-level config `config`:
/// `<stem>.saved-data.kdl` in the same directory.
pub fn path_for(config: &Path) -> PathBuf {
    let stem = config
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("printer");
    config.with_file_name(format!("{stem}.saved-data.kdl"))
}

/// The text a new saved-data file starts with.
fn header(path: &Path) -> String {
    let config = path
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_suffix(".saved-data.kdl"))
        .unwrap_or("printer");
    format!(
        "// Saved data of {config}.kdl: results the host writes (calibrations).\n\
         // Loaded after {config}.kdl and its includes, so its values win. A\n\
         // block applies only while its `depends-on` lines hold; one that does\n\
         // not is skipped with a warning and stays here. You never have to\n\
         // edit this file, but may: delete a block to forget a result.\n\
         format-version 1\n"
    )
}

/// Write `text` to `path` atomically: a temporary file in the same
/// directory, written and fsynced, renamed over it, then the directory
/// fsynced (the rename is durable). The temporary file is removed on any
/// error.
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let r = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return r;
    }
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        // Directory fsync (Unix); where a directory cannot be opened this
        // is best effort.
        if let Ok(d) = std::fs::File::open(dir) {
            d.sync_all()?;
        }
    }
    Ok(())
}

/// Can a result be saved to `path`? Its directory must take a new file,
/// and the file, when it exists, must read as KDL (a save never
/// overwrites a file it cannot edit). Checked before a calibration run, so
/// the problem is reported before the run, not after.
pub fn check_writable(path: &Path) -> Result<(), String> {
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let probe = dir.join(".kiseki-write-test.tmp");
    let r = std::fs::File::create(&probe).map(|_| ());
    let _ = std::fs::remove_file(&probe);
    r.map_err(|e| {
        format!(
            "cannot write the saved data {} ({e}): make {} writable",
            path.display(),
            dir.display()
        )
    })?;
    read(path).map(|_| ())
}

/// The file's text and document; an empty text when it does not exist.
fn read(path: &Path) -> Result<(String, KdlDocument), String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok((String::new(), KdlDocument::new()));
        }
        Err(e) => {
            return Err(format!(
                "cannot read the saved data {}: {e}",
                path.display()
            ));
        }
    };
    let doc = kiseki_kdl::parse_kdl(&text).map_err(|e| {
        format!(
            "the saved data {} is not valid KDL ({}): fix or delete it",
            path.display(),
            e.message()
        )
    })?;
    Ok((text, doc))
}

/// What identifies a result block: its node (type, and name for a named
/// type) and the sorted types of its result children.
fn identity(n: &KdlNode) -> (String, Option<KdlValue>, Vec<String>) {
    let ty = n.name().value().to_string();
    let key = crate::parse::NAMED_TYPES
        .contains(&ty.as_str())
        .then(|| {
            n.entries()
                .iter()
                .find(|e| e.name().is_none())
                .map(|e| e.value().clone())
        })
        .flatten();
    let mut kids: Vec<String> = n
        .children()
        .map_or(&[][..], |c| c.nodes())
        .iter()
        .map(|c| c.name().value().to_string())
        .filter(|t| t != kiseki_kdl::DEPENDS_ON)
        .collect();
    kids.sort();
    kids.dedup();
    (ty, key, kids)
}

/// Save one result: `block` is the KDL text of one top-level node. It
/// replaces the block of the same identity in `path` (the first one; later
/// ones of that identity are deleted, they would override it), keeping
/// the comments above the replaced block; with none it is appended; a
/// missing file is created. Everything else stays as it was. Written
/// atomically.
pub fn save(path: &Path, block: &str) -> Result<(), String> {
    prepare(path, block)?.write()
}

/// A saved-data file with one result put in, not written yet: the config
/// can be loaded with it first ([`crate::PrinterConfig::with_saved`]).
#[derive(Clone, Debug)]
pub struct Edit {
    /// The file.
    pub path: PathBuf,
    /// Its whole new text.
    pub text: String,
}

impl Edit {
    /// Write the file (atomically).
    pub fn write(&self) -> Result<(), String> {
        write_atomic(&self.path, &self.text)
            .map_err(|e| format!("writing {}: {e}", self.path.display()))
    }
}

/// The children of the node `child` in the block of `path` that saving
/// `block` would replace; none without such a block.
pub(crate) fn children_of(path: &Path, block: &str, child: &str) -> Result<Vec<KdlNode>, String> {
    let new = kiseki_kdl::parse_kdl(block).map_err(|e| format!("bad result block ({e})"))?;
    let id = new.nodes().first().map(identity);
    let (_, doc) = read(path)?;
    // The last one is in force.
    let last = doc.nodes().iter().rfind(|n| Some(identity(n)) == id);
    Ok(last
        .and_then(KdlNode::children)
        .and_then(|c| c.get(child))
        .map(|n| kiseki_kdl::children(n).to_vec())
        .unwrap_or_default())
}

/// [`save`] without the write.
pub fn prepare(path: &Path, block: &str) -> Result<Edit, String> {
    let new =
        kiseki_kdl::parse_kdl(block).map_err(|e| format!("bad result block ({e}): {block}"))?;
    let [node] = new.nodes() else {
        return Err(format!("a result block is one node: {block}"));
    };
    let id = identity(node);
    if id.2.is_empty() {
        return Err(format!("a result block holds a result: {block}"));
    }
    let (text, doc) = read(path)?;
    let same: Vec<usize> = doc
        .nodes()
        .iter()
        .enumerate()
        .filter(|(_, n)| identity(n) == id)
        .map(|(i, _)| i)
        .collect();
    let text_is_new = text.is_empty();
    let out = match same.split_first() {
        None => {
            let mut t = if text.is_empty() { header(path) } else { text };
            if !t.ends_with('\n') {
                t.push('\n');
            }
            // A file of only comments loads as no saved data; with a
            // block in it, it needs the version.
            if !text_is_new && doc.nodes().is_empty() {
                t.push_str("format-version 1\n");
            }
            t.push('\n');
            t.push_str(block.trim_end());
            t.push('\n');
            t
        }
        Some((&first, rest)) => {
            // Edit the text at the blocks' spans (the last first): the
            // rest of the file stays byte for byte.
            let span = |i: usize| {
                let s = doc.nodes()[i].span();
                let end = s.offset() + text[s.offset()..s.offset() + s.len()].trim_end().len();
                (s.offset(), end)
            };
            let mut t = text.clone();
            for &i in rest.iter().rev() {
                let (mut a, mut b) = span(i);
                let ls = t[..a].rfind('\n').map_or(0, |p| p + 1);
                if t[ls..a].trim().is_empty() {
                    a = ls;
                }
                let le = t[b..].find('\n').map_or(t.len(), |p| b + p + 1);
                if t[b..le].trim().is_empty() {
                    b = le;
                }
                t.replace_range(a..b, "");
            }
            // The span also covers a `/* */` comment after the closing
            // `}`: end at the last `}` that completes the node.
            let (a, b) = span(first);
            let b = text[a..b]
                .rmatch_indices('}')
                .map(|(p, _)| a + p + 1)
                .find(|&e| kiseki_kdl::parse_kdl(&text[a..e]).is_ok())
                .unwrap_or(b);
            t.replace_range(a..b, block.trim());
            t
        }
    };
    // What is written must read back with the block in it.
    let back = kiseki_kdl::parse_kdl(&out).map_err(|e| {
        format!(
            "saving to {}: the edited text does not parse ({e})",
            path.display()
        )
    })?;
    if back.nodes().iter().filter(|n| identity(n) == id).count() != 1 {
        return Err(format!(
            "saving to {}: the block did not land",
            path.display()
        ));
    }
    Ok(Edit {
        path: path.to_path_buf(),
        text: out,
    })
}

/// One note for each value of the config that the saved data replaced with
/// another: where the config wrote it and where the saved data sets it.
/// `own` is the merged tree before the saved data, `merged` the one after
/// it, `from` the offset the saved data starts at (it is the last file
/// read). No note quotes a value (it may be a password). What the saved
/// data only adds, sets to the same, or takes out whole (`remove control`) has
/// none.
pub(crate) fn overridden(
    ctx: &Ctx<'_>,
    rules: &MergeRules,
    own: &[KdlNode],
    merged: &[KdlNode],
    from: usize,
) -> Vec<String> {
    let mut notes = Vec::new();
    let mut note = |what: String, at: usize, by: usize| {
        let (at, by) = (ctx.origin(at), ctx.origin(by));
        let file = by.file.file_name().unwrap_or(by.file.as_os_str());
        notes.push(format!(
            "{}:{}: {what} is overridden by the saved data ({}:{}); to use the config's, delete it there",
            at.file.display(),
            at.line,
            file.display(),
            by.line
        ));
    };
    for o in own {
        let ty = o.name().value();
        let key = match rules.kind("", ty) {
            ChildKind::Keyed => o.get(0),
            _ => None,
        };
        let same = |n: &&KdlNode| n.name().value() == ty && (key.is_none() || n.get(0) == key);
        let Some(now) = merged.iter().find(same) else {
            continue;
        };
        let id = match key.and_then(|k| k.as_string()) {
            Some(k) => format!("{ty} {}", crate::quoted(k)),
            None => ty.to_string(),
        };
        // The node's own arguments and properties.
        let new = |e: &&kiseki_kdl::kdl::KdlEntry| e.span().offset() >= from;
        if args_differ(o, now)
            && let Some(e) = now.entries().iter().find(new)
        {
            note(format!("`{id}`"), o.span().offset(), e.span().offset());
        }
        for e in o.entries() {
            if let Some(k) = e.name().map(|n| n.value())
                && let Some(n) = now.entry(k).filter(new)
                && !same_value(e.value(), n.value())
            {
                let what = format!("`{k}=` of {id}");
                note(what, e.span().offset(), n.span().offset());
            }
        }
        for c in children(o) {
            let named = |n: &&KdlNode| n.name().value() == c.name().value();
            if children(now).iter().filter(named).any(|n| !differs(c, n)) {
                continue;
            }
            let by = children(now)
                .iter()
                .filter(named)
                .find(|n| n.get(0) == c.get(0))
                .or_else(|| children(now).iter().find(named))
                .and_then(|n| first_from(n, from));
            if let Some(by) = by {
                let what = format!("`{}` of {id}", c.name().value());
                note(what, c.span().offset(), by);
            }
        }
    }
    notes
}

fn children(n: &KdlNode) -> &[KdlNode] {
    n.children().map_or(&[], |c| c.nodes())
}

/// Whether a value written in `own` is not in `now`, the same node after
/// the merge. What `now` has beyond `own` does not count.
fn differs(own: &KdlNode, now: &KdlNode) -> bool {
    args_differ(own, now)
        || own.entries().iter().any(|e| {
            e.name()
                .is_some_and(|k| !now.get(k.value()).is_some_and(|v| same_value(e.value(), v)))
        })
        || children(own).iter().any(|c| {
            !children(now)
                .iter()
                .any(|n| n.name().value() == c.name().value() && !differs(c, n))
        })
}

/// Whether the arguments of `own` are not those of `now`.
fn args_differ(own: &KdlNode, now: &KdlNode) -> bool {
    let args = |n: &KdlNode| -> Vec<KdlValue> {
        n.entries()
            .iter()
            .filter(|e| e.name().is_none())
            .map(|e| e.value().clone())
            .collect()
    };
    let (own, now) = (args(own), args(now));
    !own.is_empty()
        && (own.len() != now.len() || own.iter().zip(&now).any(|(a, b)| !same_value(a, b)))
}

/// Equal, `2` and `2.0` included.
fn same_value(a: &KdlValue, b: &KdlValue) -> bool {
    let number = |v: &KdlValue| v.as_float().or_else(|| v.as_integer().map(|i| i as f64));
    a == b || number(a).is_some_and(|x| number(b) == Some(x))
}

/// The first offset at or after `from` in `n`: what the saved data wrote of
/// a node merged from it and the config.
fn first_from(n: &KdlNode, from: usize) -> Option<usize> {
    std::iter::once(n.span().offset())
        .chain(n.entries().iter().map(|e| e.span().offset()))
        .find(|o| *o >= from)
        .or_else(|| children(n).iter().find_map(|c| first_from(c, from)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("kiseki-saved-data-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_path_is_beside_the_config() {
        assert_eq!(
            path_for(Path::new("/a/b/bigfoot.kdl")),
            Path::new("/a/b/bigfoot.saved-data.kdl")
        );
        assert_eq!(path_for(Path::new("p.kdl")), Path::new("p.saved-data.kdl"));
    }

    /// A missing file is created with its header; a block is appended,
    /// then replaced in place, the rest of the file (comments, a user's
    /// own block, layout) kept byte for byte.
    #[test]
    fn save_creates_appends_and_replaces_in_place() {
        let d = dir("replace");
        let f = d.join("p.saved-data.kdl");
        save(
            &f,
            "eddy-probe \"e\" {\n    calibration {\n        rms 1\n    }\n}\n",
        )
        .unwrap();
        let t = std::fs::read_to_string(&f).unwrap();
        assert!(t.starts_with("// Saved data of p.kdl"), "{t}");
        assert!(t.contains("format-version 1\n\neddy-probe \"e\" {"), "{t}");
        // A user's edits around it.
        let user = t.replace(
            "eddy-probe \"e\" {",
            "// my note on the probe\neddy-probe \"e\" {",
        ) + "\n// keep me\nheater \"bed\" {   max-temp    100 }   // odd layout\n";
        std::fs::write(&f, &user).unwrap();
        save(
            &f,
            "eddy-probe \"e\" {\n    depends-on eddy-probe \"e\"\n    calibration {\n        rms 2\n    }\n}\n",
        )
        .unwrap();
        let t2 = std::fs::read_to_string(&f).unwrap();
        assert_eq!(
            t2,
            user.replace(
                "eddy-probe \"e\" {\n    calibration {\n        rms 1\n    }\n}",
                "eddy-probe \"e\" {\n    depends-on eddy-probe \"e\"\n    calibration {\n        rms 2\n    }\n}"
            ),
            "{t2}"
        );
        assert!(t2.contains("// my note on the probe\neddy-probe"), "{t2}");
        // Another result of the same node is a block of its own.
        save(&f, "eddy-probe \"e\" { other 1 }").unwrap();
        let t3 = std::fs::read_to_string(&f).unwrap();
        assert!(t3.starts_with(&t2), "{t3}");
        assert!(t3.ends_with("\neddy-probe \"e\" { other 1 }\n"), "{t3}");
        // Another probe's calibration too.
        save(&f, "eddy-probe \"f\" { calibration { rms 3 } }").unwrap();
        let t4 = std::fs::read_to_string(&f).unwrap();
        assert!(t4.contains("rms 2") && t4.contains("rms 3"), "{t4}");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Several blocks of one identity (a user copied one): the first is
    /// replaced, the later ones deleted (they would override it).
    #[test]
    fn save_replaces_the_first_and_drops_later_copies() {
        let d = dir("copies");
        let f = d.join("p.saved-data.kdl");
        std::fs::write(
            &f,
            "format-version 1\na \"x\" { r 1 }\nb { r 1 }\na \"x\" { depends-on b; r 2 }\n",
        )
        .unwrap();
        // `a` is not a named type here: identity by type alone.
        save(&f, "a \"x\" { r 3 }").unwrap();
        let t = std::fs::read_to_string(&f).unwrap();
        assert_eq!(t, "format-version 1\na \"x\" { r 3 }\nb { r 1 }\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A `/* */` comment after the closing `}` of the replaced block
    /// stays, as does one holding a `}`.
    #[test]
    fn save_keeps_a_block_comment_after_the_closing_brace() {
        let d = dir("comment");
        let f = d.join("p.saved-data.kdl");
        for tail in [" /* after */ ", " /* a } */ /* b\n } */", " // c }", ";"] {
            let old = format!("format-version 1\na {{\n    r 1\n}}{tail}\n// end\n");
            std::fs::write(&f, &old).unwrap();
            save(&f, "a {\n    r 2\n}").unwrap();
            let t = std::fs::read_to_string(&f).unwrap();
            assert_eq!(t, old.replace("r 1", "r 2"), "{tail:?}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// An empty or comment-only file is as good as new: the save adds the
    /// version the loader then asks for.
    #[test]
    fn save_into_an_empty_or_comment_only_file_adds_the_version() {
        let d = dir("empty");
        let f = d.join("p.saved-data.kdl");
        for old in ["", "// mine\n"] {
            std::fs::write(&f, old).unwrap();
            save(&f, "a { r 1 }").unwrap();
            let t = std::fs::read_to_string(&f).unwrap();
            assert!(
                t.starts_with(if old.is_empty() { "// Saved data" } else { old }),
                "{t}"
            );
            assert!(t.ends_with("format-version 1\n\na { r 1 }\n"), "{t}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_that_does_not_parse_is_not_overwritten() {
        let d = dir("bad");
        let f = d.join("p.saved-data.kdl");
        std::fs::write(&f, "format-version 1\na {\n").unwrap();
        let e = save(&f, "a { r 1 }").unwrap_err();
        assert!(e.contains("not valid KDL"), "{e}");
        assert!(check_writable(&f).unwrap_err().contains("not valid KDL"));
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            "format-version 1\na {\n"
        );
        // A block without a result is refused.
        std::fs::remove_file(&f).unwrap();
        assert!(save(&f, "a { depends-on b }").is_err());
        assert!(save(&f, "a; b").is_err());
        assert!(!f.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn write_atomic_replaces_and_reports() {
        let d = dir("atomic");
        let f = d.join("p.saved-data.kdl");
        write_atomic(&f, "a").unwrap();
        write_atomic(&f, "b").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "b");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        assert!(check_writable(&f).is_ok());
        let missing = d.join("no/such/dir/p.saved-data.kdl");
        let e = check_writable(&missing).unwrap_err();
        assert!(e.contains("cannot write the saved data"), "{e}");
        assert!(write_atomic(&missing, "x").is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
