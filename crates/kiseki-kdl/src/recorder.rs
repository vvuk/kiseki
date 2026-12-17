// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The vocabulary recorder: while a test has it on ([`start`]), the shape
//! and value helpers ([`crate::shape`], [`crate::unknown_child`],
//! [`crate::v_enum`]) write down what the parser checked each node
//! against: its properties, argument count and whether it takes
//! children, the children it lists for an unknown child, the words of an
//! enum. [`finish`] turns the offsets into node paths (`axis/homing`) by
//! parsing each file again, and the schema tests compare the result with
//! the schema files (`crate::schema::check`).
//!
//! Off (the default, and always in the daemon) a hook is one
//! thread-local read. The recording is per thread: a test turns it on,
//! loads files and takes it on the same thread.

use crate::{Ctx, KdlDocument, KdlEntry, KdlNode};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Which entry of a node an enum was read from.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EntryKey {
    /// A property.
    Prop(String),
    /// The argument with this index.
    Arg(usize),
}

/// What [`crate::shape`] was given for the nodes at one path (the union
/// over every node there: several variants of a node share a path).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShapeRec {
    /// Allowed properties.
    pub props: BTreeSet<String>,
    /// Most arguments allowed (`usize::MAX`: not checked).
    pub max_args: usize,
    /// Children allowed.
    pub children: bool,
}

/// A recording, by node path.
#[derive(Clone, Debug, Default)]
pub struct Recording {
    /// The shape of each node path the parser checked.
    pub shapes: BTreeMap<String, ShapeRec>,
    /// The children the parser allows under a parent path, from its
    /// unknown-child diagnostics (`""` the top level).
    pub allowed: BTreeMap<String, BTreeSet<String>>,
    /// The words of each enum, by node path and entry.
    pub enums: BTreeMap<(String, EntryKey), BTreeSet<String>>,
    /// Records whose offset matched no node or entry of its file (a node
    /// the parser made itself).
    pub unresolved: usize,
}

enum Raw {
    Shape {
        props: Vec<String>,
        max_args: usize,
        children: bool,
    },
    Allowed(Vec<String>),
    Enum(Vec<String>),
}

#[derive(Default)]
struct State {
    files: BTreeMap<PathBuf, String>,
    records: Vec<(PathBuf, usize, Raw)>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// Turn the recorder on for this thread (a recording already running is
/// dropped).
pub fn start() {
    STATE.with(|s| *s.borrow_mut() = Some(State::default()));
}

fn record(ctx: &Ctx<'_>, offset: usize, raw: Raw) {
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            let (file, src, local) = ctx.locate(offset);
            if !st.files.contains_key(file) {
                st.files.insert(file.to_path_buf(), src.to_string());
            }
            st.records.push((file.to_path_buf(), local, raw));
        }
    });
}

/// Record the shape `node` is checked against. [`crate::shape`] calls
/// it; a parser whose node has variants with different shapes (each
/// variant checked with its own) calls it with the union, so the path
/// records every variant's vocabulary whichever one a file uses.
pub fn shape(ctx: &Ctx<'_>, node: &KdlNode, max_args: usize, props: &[&str], children: bool) {
    record(
        ctx,
        node.span().offset(),
        Raw::Shape {
            props: props.iter().map(|p| (*p).to_string()).collect(),
            max_args,
            children,
        },
    );
}

/// Record the children a parser allows beside `child`, a child it does
/// not know (`allowed` comma-separated). [`crate::unknown_child`] calls
/// it; a parser that words its own unknown-node diagnostic calls it too.
pub fn unknown_child(ctx: &Ctx<'_>, child: &KdlNode, allowed: &str) {
    record(
        ctx,
        child.span().offset(),
        Raw::Allowed(
            allowed
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect(),
        ),
    );
}

/// Record the words an enum entry `e` may take. [`crate::v_enum`] calls
/// it; a parser with its own enum check calls it too.
pub fn enumeration(ctx: &Ctx<'_>, e: &KdlEntry, words: Vec<String>) {
    record(ctx, e.span().offset(), Raw::Enum(words));
}

/// Where each node and entry of a file is: offset to path, and entry
/// offset to its node's path and key.
#[derive(Default)]
struct Index {
    nodes: BTreeMap<usize, String>,
    entries: BTreeMap<usize, (String, EntryKey)>,
}

fn index(nodes: &[KdlNode], parent: &str, ix: &mut Index) {
    for n in nodes {
        let path = crate::schema::join(parent, n.name().value());
        ix.nodes.insert(n.span().offset(), path.clone());
        let mut i = 0;
        for e in n.entries() {
            let key = match e.name() {
                Some(k) => EntryKey::Prop(k.value().to_string()),
                None => {
                    i += 1;
                    EntryKey::Arg(i - 1)
                }
            };
            ix.entries.insert(e.span().offset(), (path.clone(), key));
        }
        index(crate::children(n), &path, ix);
    }
}

/// Turn the recorder off and return what it saw in the files `keep`
/// accepts (a printer config's load also reads board files and plugin
/// manifests, which have their own vocabularies).
pub fn finish(keep: impl Fn(&Path) -> bool) -> Recording {
    let st = STATE.with(|s| s.borrow_mut().take()).unwrap_or_default();
    let mut idx: BTreeMap<PathBuf, Index> = BTreeMap::new();
    for (f, src) in &st.files {
        let mut ix = Index::default();
        if let Ok(doc) = KdlDocument::parse_v2(src) {
            index(doc.nodes(), "", &mut ix);
        }
        idx.insert(f.clone(), ix);
    }
    let mut rec = Recording::default();
    for (file, off, raw) in st.records {
        if !keep(&file) {
            continue;
        }
        let Some(ix) = idx.get(&file) else {
            rec.unresolved += 1;
            continue;
        };
        match raw {
            Raw::Shape {
                props,
                max_args,
                children,
            } => {
                let Some(path) = ix.nodes.get(&off) else {
                    rec.unresolved += 1;
                    continue;
                };
                let s = rec.shapes.entry(path.clone()).or_default();
                s.props.extend(props);
                s.max_args = s.max_args.max(max_args);
                s.children |= children;
            }
            Raw::Allowed(names) => {
                let Some(path) = ix.nodes.get(&off) else {
                    rec.unresolved += 1;
                    continue;
                };
                // A parser that refuses every child of a node it let
                // `shape` allow children on lists `(none)`: no children.
                let parent = path.rsplit_once('/').map_or("", |p| p.0).to_string();
                let names = names.into_iter().filter(|n| n != "(none)");
                rec.allowed.entry(parent).or_default().extend(names);
            }
            Raw::Enum(words) => {
                let Some(at) = ix.entries.get(&off) else {
                    rec.unresolved += 1;
                    continue;
                };
                rec.enums.entry(at.clone()).or_default().extend(words);
            }
        }
    }
    rec
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{children, shape, unknown_child, v_enum};

    #[test]
    fn records_by_path() {
        let src = "a 1 {\n  b k=\"x\" { probe; }\n}\na 2\n";
        let path = Path::new("r.kdl");
        start();
        let mut ctx = Ctx::new(path, src);
        let doc = crate::parse_document(&mut ctx).unwrap();
        for a in doc.nodes() {
            shape(&mut ctx, a, 1, &["p"], true);
            for b in children(a) {
                shape(&mut ctx, b, 0, &["k"], true);
                let k = crate::prop(b, "k").unwrap();
                v_enum(&mut ctx, k, &[("x", 1), ("y", 2)]);
                for c in children(b) {
                    unknown_child(&mut ctx, "b", c, "c, d");
                }
            }
        }
        let rec = finish(|_| true);
        assert_eq!(rec.unresolved, 0);
        assert_eq!(rec.shapes["a"].max_args, 1);
        assert!(rec.shapes["a/b"].props.contains("k"));
        assert_eq!(rec.allowed["a/b"].len(), 2);
        assert_eq!(
            rec.enums[&("a/b".to_string(), EntryKey::Prop("k".into()))].len(),
            2
        );
        // Off again: nothing is recorded.
        shape(&mut ctx, &doc.nodes()[0], 1, &[], false);
        assert!(finish(|_| true).shapes.is_empty());
    }
}
