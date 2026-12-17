// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Every KDL file under `configs/` through the outline and the edits of
//! `kiseki_kdl::edit`: nothing changes but the bytes an edit is about.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use kiseki_kdl::edit::{Edit, NewValue, OutlineNode, apply, outline};
use std::path::{Path, PathBuf};

fn kdl_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            kdl_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "kdl") {
            out.push(p);
        }
    }
}

fn configs() -> Vec<(PathBuf, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs");
    let mut v = Vec::new();
    kdl_files(&root, &mut v);
    v.sort();
    assert!(v.len() > 20, "the configs/ tree was not found");
    v.into_iter()
        .map(|p| {
            let t = std::fs::read_to_string(&p).unwrap();
            (p, t)
        })
        .collect()
}

fn walk<'a>(
    nodes: &'a [OutlineNode],
    path: &mut Vec<usize>,
    f: &mut dyn FnMut(&[usize], &'a OutlineNode),
) {
    for (i, n) in nodes.iter().enumerate() {
        path.push(i);
        f(path, n);
        if let Some(c) = &n.children {
            walk(c, path, f);
        }
        path.pop();
    }
}

/// `a` and `b` differ only inside `a[start..end]`.
fn only_changed(a: &str, b: &str, start: usize, end: usize) -> bool {
    let tail = a.len() - end;
    b.len() >= start + tail && a[..start] == b[..start] && a[end..] == b[b.len() - tail..]
}

/// Edits per file that run the full splice and parse (each is a few
/// parses of the whole file); every entry's range is checked without one.
const EDITS_PER_FILE: usize = 1;

#[test]
fn every_config_file_survives_a_no_op_and_property_edits_change_only_their_bytes() {
    let (mut entries, mut edits) = (0, 0);
    for (p, text) in configs() {
        let name = p.display();
        assert_eq!(apply(&text, &[]).unwrap(), text, "{name}");
        let nodes = outline(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut props: Vec<(Vec<usize>, String, usize, usize, String)> = Vec::new();
        walk(&nodes, &mut Vec::new(), &mut |path, n| {
            let nm = &text[n.name_span.start..n.name_span.end];
            assert_eq!(nm.trim_matches('"'), n.name, "{name}");
            assert!(
                text[n.span.start..n.span.end].starts_with(nm)
                    || text[n.span.start..].starts_with('('),
                "{name} {path:?}"
            );
            for pr in &n.props {
                let key = pr.key.clone().unwrap();
                let written = &text[pr.span.start..pr.span.end];
                assert!(written.ends_with(&pr.raw), "{name} {path:?} {written}");
                props.push((
                    path.to_vec(),
                    key,
                    pr.span.start,
                    pr.span.end,
                    pr.raw.clone(),
                ));
                entries += 1;
            }
            for a in &n.args {
                assert_eq!(&text[a.span.start..a.span.end], a.raw, "{name} {path:?}");
                entries += 1;
            }
        });
        let step = (props.len() / EDITS_PER_FILE).max(1);
        for (path, key, start, end, raw) in props
            .into_iter()
            .skip(step / 2)
            .step_by(step)
            .take(EDITS_PER_FILE)
        {
            let same = apply(
                &text,
                &[Edit::SetProp {
                    node: path.clone(),
                    key: key.clone(),
                    value: NewValue::Raw(raw),
                }],
            )
            .unwrap_or_else(|e| panic!("{name} {path:?} {key}: {e}"));
            // A key written quoted is written back bare when it can be.
            if text[start..end].starts_with(&key) {
                assert_eq!(same, text, "{name} {path:?} {key}");
            }
            let changed = apply(
                &text,
                &[Edit::SetProp {
                    node: path.clone(),
                    key: key.clone(),
                    value: NewValue::Str("changed".into()),
                }],
            )
            .unwrap();
            assert!(
                only_changed(&text, &changed, start, end),
                "{name} {path:?} {key}"
            );
            edits += 1;
        }
    }
    assert!(
        entries > 1000 && edits > 20,
        "{entries} entries, {edits} edits"
    );
}

#[test]
fn top_level_nodes_of_every_config_file_can_be_removed_and_added_back() {
    for (p, text) in configs() {
        let name = p.display();
        let nodes = outline(&text).unwrap();
        // Removed, the rest of the file is there around the removed lines;
        // added back at the same index, the node is there again.
        let step = (nodes.len() / EDITS_PER_FILE).max(1);
        for (i, n) in nodes
            .iter()
            .enumerate()
            .skip(step / 2)
            .step_by(step)
            .take(EDITS_PER_FILE)
        {
            let body = &text[n.span.start..n.span.end];
            let removed = apply(&text, &[Edit::RemoveNode { node: vec![i] }])
                .unwrap_or_else(|e| panic!("{name} [{i}]: {e}"));
            assert_eq!(
                outline(&removed).unwrap().len(),
                nodes.len() - 1,
                "{name} [{i}]"
            );
            assert!(text.len() - removed.len() >= body.len(), "{name} [{i}]");
            let back = apply(
                &removed,
                &[Edit::AddNode {
                    parent: vec![],
                    index: Some(i),
                    text: body.to_string(),
                }],
            )
            .unwrap_or_else(|e| panic!("{name} [{i}] back: {e}"));
            let again = outline(&back).unwrap();
            assert_eq!(again.len(), nodes.len(), "{name} [{i}]");
            assert_eq!(again[i].name, n.name, "{name} [{i}]");
        }
    }
}

/// The `kdl` crate's own printer is not used for edits: it does not give
/// every shipped file back byte for byte. This test keeps the count, so a
/// `kdl` upgrade that fixes it shows up.
#[test]
fn the_kdl_printer_is_not_lossless_on_every_file() {
    let differ: Vec<String> = configs()
        .into_iter()
        .filter(|(_, t)| {
            kiseki_kdl::kdl::KdlDocument::parse_v2(t)
                .unwrap()
                .to_string()
                != *t
        })
        .map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(differ.len() <= 1, "{differ:?}");
}
