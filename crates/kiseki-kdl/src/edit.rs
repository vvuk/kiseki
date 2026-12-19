// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Lossless structured edits of KDL text: the outline of a document (each
//! node with the byte ranges of its name, entries and child block) and
//! edit operations that splice the text at those ranges.
//!
//! The text is the source of truth. An edit replaces, inserts or deletes
//! only the bytes it is about; every other byte of the file, comments and
//! formatting included, stays as it was. Nothing is printed back from a
//! parsed tree (the `kdl` crate's printer does not reproduce every file
//! byte for byte). Each edit is applied to the text the one before it
//! produced, parsed again; the text after every edit must parse as KDL v2,
//! or the edits are refused as a whole.
//!
//! Node paths are child indices from the document root: `[3, 0]` is the
//! first child of the fourth top-level node. Slash-dashed (`/-`) nodes are
//! comments and have no index.

use crate::{Ctx, Diagnostic};
use kdl::{KdlDocument, KdlEntry, KdlNode, KdlValue};
use std::path::Path;

/// One indentation step of a child block the edits create.
pub const INDENT: &str = "    ";

/// A byte range of the text, `start..end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    /// First byte.
    pub start: usize,
    /// One past the last byte.
    pub end: usize,
}

/// `kdl`'s span (`miette::SourceSpan`) as a [`Span`].
macro_rules! span {
    ($s:expr) => {{
        let s = $s;
        Span {
            start: s.offset(),
            end: s.offset() + s.len(),
        }
    }};
}

/// A value as parsed.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// A string.
    Str(String),
    /// An integer.
    Int(i128),
    /// A float (`#inf`, `#-inf`, `#nan` included).
    Float(f64),
    /// `#true` or `#false`.
    Bool(bool),
    /// `#null`.
    Null,
}

impl Value {
    fn of(v: &KdlValue) -> Value {
        match v {
            KdlValue::String(s) => Value::Str(s.clone()),
            KdlValue::Integer(i) => Value::Int(*i),
            KdlValue::Float(f) => Value::Float(*f),
            KdlValue::Bool(b) => Value::Bool(*b),
            KdlValue::Null => Value::Null,
        }
    }
}

/// An argument or property of an outlined node.
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineEntry {
    /// The property key (`None` for an argument).
    pub key: Option<String>,
    /// The value.
    pub value: Value,
    /// The value as written (type annotation included).
    pub raw: String,
    /// The whole entry (`key=value` for a property).
    pub span: Span,
}

/// One node of the outline.
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineNode {
    /// The node name.
    pub name: String,
    /// The node, from its name (or type annotation) to its last byte.
    pub span: Span,
    /// The name as written.
    pub name_span: Span,
    /// The arguments, in order.
    pub args: Vec<OutlineEntry>,
    /// The properties, in order.
    pub props: Vec<OutlineEntry>,
    /// The children (`None`: the node has no child block).
    pub children: Option<Vec<OutlineNode>>,
    /// The child block, braces included (`None`: no block).
    pub children_span: Option<Span>,
}

/// The outline of `text`, or the first syntax problem (its file is empty).
pub fn outline(text: &str) -> Result<Vec<OutlineNode>, Diagnostic> {
    let doc = parse(text)?;
    Ok(doc.nodes().iter().map(|n| outline_node(text, n)).collect())
}

fn outline_node(text: &str, n: &KdlNode) -> OutlineNode {
    let entry = |e: &KdlEntry| {
        let span = span!(e.span());
        let raw = match e.name() {
            Some(k) => {
                // The value after `key=` (whitespace is not allowed
                // around `=` in KDL v2, but stay safe).
                let ks = span!(k.span());
                let from = text[ks.end..span.end]
                    .find('=')
                    .map_or(ks.end, |i| ks.end + i + 1);
                text[from..span.end].trim().to_string()
            }
            None => text[span.start..span.end].to_string(),
        };
        OutlineEntry {
            key: e.name().map(|k| k.value().to_string()),
            value: Value::of(e.value()),
            raw,
            span,
        }
    };
    let (props, args): (Vec<_>, Vec<_>) =
        n.entries().iter().map(entry).partition(|e| e.key.is_some());
    let children_span = block_span(text, n);
    OutlineNode {
        name: n.name().value().to_string(),
        span: node_span(text, n),
        name_span: span!(n.name().span()),
        args,
        props,
        children: n
            .children()
            .map(|c| c.nodes().iter().map(|k| outline_node(text, k)).collect()),
        children_span,
    }
}

/// A value to write.
#[derive(Clone, Debug, PartialEq)]
pub enum NewValue {
    /// A string (written quoted).
    Str(String),
    /// An integer.
    Int(i64),
    /// A float.
    Float(f64),
    /// `#true` or `#false`.
    Bool(bool),
    /// `#null`.
    Null,
    /// KDL text of one value, written as it is (`40.0`, `(u8)3`).
    Raw(String),
}

/// One edit operation.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// Set property `key` of `node` (replaced in place, or added after the
    /// last entry).
    SetProp {
        /// The node.
        node: Vec<usize>,
        /// The key.
        key: String,
        /// The value.
        value: NewValue,
    },
    /// Remove property `key` of `node` (every occurrence).
    RemoveProp {
        /// The node.
        node: Vec<usize>,
        /// The key.
        key: String,
    },
    /// Set argument `index` of `node`; `index` equal to the number of
    /// arguments adds one after the last.
    SetArg {
        /// The node.
        node: Vec<usize>,
        /// Which argument.
        index: usize,
        /// The value.
        value: NewValue,
    },
    /// Set the first argument of the child named `child` of `node` (a
    /// plain value child such as `microsteps 16`); the child is added last
    /// when there is none.
    SetChildValue {
        /// The node.
        node: Vec<usize>,
        /// The child's name.
        child: String,
        /// The value.
        value: NewValue,
    },
    /// Insert one node (its KDL text) under `parent` (`[]`: top level) at
    /// `index` (`None`: last).
    AddNode {
        /// The parent.
        parent: Vec<usize>,
        /// Position among the parent's children.
        index: Option<usize>,
        /// KDL text of exactly one node.
        text: String,
    },
    /// Remove a node with its line (when it is alone on it).
    RemoveNode {
        /// The node.
        node: Vec<usize>,
    },
    /// Move a node: removed, then inserted under `to_parent` at `index`
    /// (the position it has afterwards; `to_parent` names the parent as
    /// it is before the move).
    MoveNode {
        /// The node.
        node: Vec<usize>,
        /// The new parent.
        to_parent: Vec<usize>,
        /// Its position there.
        index: usize,
    },
}

impl Edit {
    /// The operation's wire name.
    pub fn op(&self) -> &'static str {
        match self {
            Edit::SetProp { .. } => "set-prop",
            Edit::RemoveProp { .. } => "remove-prop",
            Edit::SetArg { .. } => "set-arg",
            Edit::SetChildValue { .. } => "set-child-value",
            Edit::AddNode { .. } => "add-node",
            Edit::RemoveNode { .. } => "remove-node",
            Edit::MoveNode { .. } => "move-node",
        }
    }
}

/// Why edits were refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditError(pub String);

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EditError {}

/// Apply `edits` to `text` in order; the new text. The text must parse
/// before the first edit and after every one.
pub fn apply(text: &str, edits: &[Edit]) -> Result<String, EditError> {
    let mut cur = text.to_string();
    let mut doc =
        parse(&cur).map_err(|d| EditError(format!("the text does not parse: {}", d.message)))?;
    for (i, e) in edits.iter().enumerate() {
        let next = apply_one(&cur, &doc, e)
            .map_err(|m| EditError(format!("edit {} ({}): {m}", i + 1, e.op())))?;
        doc = parse(&next).map_err(|d| {
            EditError(format!(
                "edit {} ({}) leaves text that does not parse: {}",
                i + 1,
                e.op(),
                d.message
            ))
        })?;
        cur = next;
    }
    Ok(cur)
}

fn parse(text: &str) -> Result<KdlDocument, Diagnostic> {
    let mut ctx = Ctx::new(Path::new(""), text);
    match crate::parse_document(&mut ctx) {
        Some(d) => Ok(d),
        None => {
            Err(ctx.errors.into_iter().next().unwrap_or_else(|| {
                Diagnostic::file(Path::new(""), "KDL syntax error".into(), None)
            }))
        }
    }
}

/// One edit of `text`, whose parse is `doc`.
fn apply_one(text: &str, doc: &KdlDocument, e: &Edit) -> Result<String, String> {
    match e {
        Edit::SetProp { node, key, value } => {
            let n = node_at(doc, node)?;
            let v = render(value, true)?;
            let k = render_key(key)?;
            let new = format!("{k}={v}");
            match n
                .entries()
                .iter()
                .rev()
                .find(|en| en.name().is_some_and(|nm| nm.value() == key))
            {
                Some(en) => Ok(splice(text, span!(en.span()), &new)),
                None => {
                    let at = head_end(n);
                    Ok(splice(
                        text,
                        Span { start: at, end: at },
                        &format!(" {new}"),
                    ))
                }
            }
        }
        Edit::RemoveProp { node, key } => {
            let n = node_at(doc, node)?;
            // Each removal takes the whitespace before the entry; from the
            // last one back, so the earlier spans stay valid.
            let mut out = text.to_string();
            let entries = n.entries();
            let mut found = false;
            for (i, en) in entries.iter().enumerate().rev() {
                if en.name().is_some_and(|nm| nm.value() == key) {
                    found = true;
                    let s = span!(en.span());
                    let before = if i == 0 {
                        span!(n.name().span()).end
                    } else {
                        span!(entries[i - 1].span()).end
                    };
                    let start = if out[before..s.start].trim().is_empty() {
                        before
                    } else {
                        s.start
                    };
                    out = splice(&out, Span { start, end: s.end }, "");
                }
            }
            if found {
                Ok(out)
            } else {
                Err(format!("the node has no property `{key}`"))
            }
        }
        Edit::SetArg { node, index, value } => {
            let n = node_at(doc, node)?;
            let v = render(value, false)?;
            let args: Vec<&KdlEntry> = n.entries().iter().filter(|e| e.name().is_none()).collect();
            match args.get(*index) {
                Some(a) => Ok(splice(text, span!(a.span()), &v)),
                None if *index == args.len() => {
                    let at = args
                        .last()
                        .map_or(span!(n.name().span()).end, |a| span!(a.span()).end);
                    Ok(splice(text, Span { start: at, end: at }, &format!(" {v}")))
                }
                None => Err(format!(
                    "the node has {} argument(s); index {index} is past the end",
                    args.len()
                )),
            }
        }
        Edit::SetChildValue { node, child, value } => {
            let n = node_at(doc, node)?;
            let v = render(value, false)?;
            let kids = n.children().map(|c| c.nodes()).unwrap_or_default();
            match kids.iter().position(|k| k.name().value() == child) {
                Some(i) => {
                    let mut p = node.clone();
                    p.push(i);
                    apply_one(
                        text,
                        doc,
                        &Edit::SetArg {
                            node: p,
                            index: 0,
                            value: NewValue::Raw(v),
                        },
                    )
                }
                None => {
                    let name = render_key(child)?;
                    add_node(text, doc, node, None, &format!("{name} {v}"))
                }
            }
        }
        Edit::AddNode {
            parent,
            index,
            text: t,
        } => add_node(text, doc, parent, *index, t),
        Edit::RemoveNode { node } => {
            let n = node_at(doc, node)?;
            Ok(splice(text, removal(text, n), ""))
        }
        Edit::MoveNode {
            node,
            to_parent,
            index,
        } => {
            let n = node_at(doc, node)?;
            if to_parent.starts_with(node) {
                return Err("a node cannot move into itself".into());
            }
            let s = node_span(text, n);
            let own = indent_at(text, s.start);
            let body = dedent(&text[s.start..s.end], &own);
            let removed = splice(text, removal(text, n), "");
            // The parent path as it is after the removal: a later sibling
            // of the moved node (or of one of its ancestors) moved up one.
            let (last, up) = node.split_last().ok_or("an empty node path")?;
            let mut target = to_parent.clone();
            if target.len() > up.len() && target.starts_with(up) && target[up.len()] > *last {
                target[up.len()] -= 1;
            }
            let doc2 = parse(&removed).map_err(|d| d.message)?;
            add_node(&removed, &doc2, &target, Some(*index), &body)
        }
    }
}

/// The node at `path`.
fn node_at<'a>(doc: &'a KdlDocument, path: &[usize]) -> Result<&'a KdlNode, String> {
    let (first, rest) = path.split_first().ok_or("an empty node path")?;
    let mut n = doc
        .nodes()
        .get(*first)
        .ok_or_else(|| format!("no node at {path:?}"))?;
    for i in rest {
        n = n
            .children()
            .and_then(|c| c.nodes().get(*i))
            .ok_or_else(|| format!("no node at {path:?}"))?;
    }
    Ok(n)
}

/// `text` with `span` replaced by `with`.
fn splice(text: &str, span: Span, with: &str) -> String {
    let mut s = String::with_capacity(text.len() + with.len());
    s.push_str(&text[..span.start]);
    s.push_str(with);
    s.push_str(&text[span.end..]);
    s
}

/// The node from its first byte to its last (the parser's span can end
/// in whitespace).
fn node_span(text: &str, n: &KdlNode) -> Span {
    let s = span!(n.span());
    let end = s.start + text[s.start..s.end].trim_end().len();
    // A child block ends the node: its `}` is the last byte.
    let end = block_span(text, n).map_or(end, |b| end.max(b.end));
    Span {
        start: s.start,
        end,
    }
}

/// Where the node's head (name and entries) ends.
fn head_end(n: &KdlNode) -> usize {
    n.entries()
        .iter()
        .map(|e| span!(e.span()).end)
        .chain(std::iter::once(span!(n.name().span()).end))
        .max()
        .unwrap_or(0)
}

/// The node's child block, braces included.
fn block_span(text: &str, n: &KdlNode) -> Option<Span> {
    n.children()?;
    let open = skip_space(text, head_end(n));
    if text.as_bytes().get(open) != Some(&b'{') {
        return None;
    }
    let close = matching_brace(text, open)?;
    Some(Span {
        start: open,
        end: close + 1,
    })
}

/// The `}` matching the `{` at `open`, skipping strings and comments.
fn matching_brace(text: &str, open: usize) -> Option<usize> {
    let b = text.as_bytes();
    let mut depth = 0usize;
    let mut i = open;
    while i < b.len() {
        match b[i] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            b'"' | b'#' => {
                i = skip_string(text, i);
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                i = text[i..].find('\n').map_or(b.len(), |p| i + p);
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = skip_block_comment(text, i);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Past a string starting at `i` (`"..."`, `"""..."""`, raw `#"..."#`);
/// a `#` that starts no string (`#true`) is stepped over.
fn skip_string(text: &str, i: usize) -> usize {
    let b = text.as_bytes();
    let hashes = b[i..].iter().take_while(|c| **c == b'#').count();
    let q = i + hashes;
    if b.get(q) != Some(&b'"') {
        return i + hashes.max(1);
    }
    let triple = text[q..].starts_with("\"\"\"");
    let open = if triple { 3 } else { 1 };
    let close: String = format!(
        "{}{}",
        if triple { "\"\"\"" } else { "\"" },
        "#".repeat(hashes)
    );
    let mut j = q + open;
    while j < b.len() {
        if hashes == 0 && b[j] == b'\\' {
            j += 2;
            continue;
        }
        if b[j..].starts_with(close.as_bytes()) {
            return j + close.len();
        }
        j += 1;
    }
    b.len()
}

fn skip_block_comment(text: &str, i: usize) -> usize {
    let b = text.as_bytes();
    let mut depth = 0usize;
    let mut j = i;
    while j + 1 < b.len() {
        if b[j] == b'/' && b[j + 1] == b'*' {
            depth += 1;
            j += 2;
        } else if b[j] == b'*' && b[j + 1] == b'/' {
            depth -= 1;
            j += 2;
            if depth == 0 {
                return j;
            }
        } else {
            j += 1;
        }
    }
    b.len()
}

/// Past whitespace, newlines, comments and line continuations from `i`.
fn skip_space(text: &str, mut i: usize) -> usize {
    let b = text.as_bytes();
    loop {
        match b.get(i) {
            Some(b' ' | b'\t' | b'\r' | b'\n' | b'\\') => i += 1,
            Some(b'/') if b.get(i + 1) == Some(&b'/') => {
                i = text[i..].find('\n').map_or(b.len(), |p| i + p);
            }
            Some(b'/') if b.get(i + 1) == Some(&b'*') => i = skip_block_comment(text, i),
            _ => return i,
        }
    }
}

/// The start of the line holding `pos`.
fn line_start(text: &str, pos: usize) -> usize {
    text[..pos].rfind('\n').map_or(0, |p| p + 1)
}

/// The indentation of the line holding `pos`.
fn indent_at(text: &str, pos: usize) -> String {
    let ls = line_start(text, pos);
    text[ls..]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect()
}

/// Whether only whitespace stands before `pos` on its line.
fn first_on_line(text: &str, pos: usize) -> bool {
    text[line_start(text, pos)..pos].trim().is_empty()
}

/// After a node's last byte `end`: past `;` and a comment to the end of
/// the line, newline included; `None` when something else follows on the
/// line.
fn line_tail_end(text: &str, end: usize) -> Option<usize> {
    let b = text.as_bytes();
    let mut i = end;
    let spaces = |i: &mut usize| {
        while matches!(b.get(*i), Some(b' ' | b'\t')) {
            *i += 1;
        }
    };
    spaces(&mut i);
    if b.get(i) == Some(&b';') {
        i += 1;
        spaces(&mut i);
    }
    if text[i..].starts_with("//") {
        i = text[i..].find('\n').map_or(b.len(), |p| i + p);
    }
    match b.get(i) {
        None => Some(i),
        Some(b'\n') => Some(i + 1),
        Some(b'\r') if b.get(i + 1) == Some(&b'\n') => Some(i + 2),
        _ => None,
    }
}

/// What removing a node deletes: its whole line when it is alone on it,
/// else the node and its `;`.
fn removal(text: &str, n: &KdlNode) -> Span {
    let s = node_span(text, n);
    let b = text.as_bytes();
    if first_on_line(text, s.start)
        && let Some(end) = line_tail_end(text, s.end)
    {
        return Span {
            start: line_start(text, s.start),
            end,
        };
    }
    let mut end = s.end;
    while matches!(b.get(end), Some(b' ' | b'\t')) {
        end += 1;
    }
    if b.get(end) == Some(&b';') {
        end += 1;
        while matches!(b.get(end), Some(b' ' | b'\t')) {
            end += 1;
        }
    }
    Span {
        start: s.start,
        end,
    }
}

/// `body`'s lines after the first with `own` taken off their start.
fn dedent(body: &str, own: &str) -> String {
    let mut out = String::new();
    for (i, l) in body.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
            out.push_str(l.strip_prefix(own).unwrap_or(l));
        } else {
            out.push_str(l);
        }
    }
    out
}

/// The line ending of `text`: `\r\n` when its first line ends so.
fn line_ending(text: &str) -> &'static str {
    match text.find('\n') {
        Some(p) if p > 0 && text.as_bytes()[p - 1] == b'\r' => "\r\n",
        _ => "\n",
    }
}

/// `body`'s lines after the first indented by `ind` (blank lines stay
/// empty), joined with `nl`.
fn indent(body: &str, ind: &str, nl: &str) -> String {
    let mut out = String::new();
    for (i, l) in body.trim().split('\n').enumerate() {
        if i > 0 {
            out.push_str(nl);
            if !l.trim().is_empty() {
                out.push_str(ind);
            }
        }
        out.push_str(l.trim_end_matches('\r'));
    }
    out
}

fn add_node(
    text: &str,
    doc: &KdlDocument,
    parent: &[usize],
    index: Option<usize>,
    body: &str,
) -> Result<String, String> {
    match crate::parse_kdl(body) {
        Ok(d) if d.nodes().len() == 1 => {}
        Ok(d) => {
            return Err(format!(
                "the text must be exactly one node, it is {}",
                d.nodes().len()
            ));
        }
        Err(e) => return Err(format!("the node text does not parse: {e}")),
    }
    let (siblings, parent_node): (&[KdlNode], Option<&KdlNode>) = if parent.is_empty() {
        (doc.nodes(), None)
    } else {
        let p = node_at(doc, parent)?;
        (p.children().map(|c| c.nodes()).unwrap_or_default(), Some(p))
    };
    let nl = line_ending(text);
    let index = index.unwrap_or(siblings.len());
    if index > siblings.len() {
        return Err(format!(
            "index {index} is past the end ({} children)",
            siblings.len()
        ));
    }
    if let Some(next) = siblings.get(index) {
        let s = node_span(text, next);
        let ind = indent_at(text, s.start);
        let new = indent(body, &ind, nl);
        return Ok(if first_on_line(text, s.start) {
            let ls = line_start(text, s.start);
            splice(
                text,
                Span { start: ls, end: ls },
                &format!("{ind}{new}{nl}"),
            )
        } else {
            splice(
                text,
                Span {
                    start: s.start,
                    end: s.start,
                },
                &format!("{new}; "),
            )
        });
    }
    if let Some(last) = siblings.last() {
        let s = node_span(text, last);
        let ind = indent_at(text, s.start);
        let new = indent(body, &ind, nl);
        return Ok(match line_tail_end(text, s.end) {
            Some(p) if first_on_line(text, s.start) => {
                if p > 0 && text.as_bytes()[p - 1] == b'\n' {
                    splice(text, Span { start: p, end: p }, &format!("{ind}{new}{nl}"))
                } else {
                    splice(text, Span { start: p, end: p }, &format!("{nl}{ind}{new}"))
                }
            }
            _ => splice(
                text,
                Span {
                    start: s.end,
                    end: s.end,
                },
                &format!("; {new}"),
            ),
        });
    }
    match parent_node {
        None => {
            let new = indent(body, "", nl);
            Ok(if text.trim().is_empty() || text.ends_with('\n') {
                format!("{text}{new}{nl}")
            } else {
                format!("{text}{nl}{new}{nl}")
            })
        }
        Some(p) => {
            let ps = node_span(text, p);
            let ind = indent_at(text, ps.start);
            let inner = format!("{ind}{INDENT}");
            let new = indent(body, &inner, nl);
            match block_span(text, p) {
                // A block with no nodes: what it holds (comments) stays,
                // the node goes after it.
                Some(b) => {
                    let kept = text[b.start + 1..b.end - 1].trim_end();
                    Ok(splice(
                        text,
                        Span {
                            start: b.start + 1,
                            end: b.end - 1,
                        },
                        &format!("{kept}{nl}{inner}{new}{nl}{ind}"),
                    ))
                }
                None if p.children().is_some() => Err("cannot find the node's child block".into()),
                None => {
                    let at = head_end(p);
                    Ok(splice(
                        text,
                        Span { start: at, end: at },
                        &format!(" {{{nl}{inner}{new}{nl}{ind}}}"),
                    ))
                }
            }
        }
    }
}

/// A value as KDL text (`prop`: the value of a property).
fn render(v: &NewValue, prop: bool) -> Result<String, String> {
    let s = match v {
        NewValue::Str(s) => quote(s),
        NewValue::Int(i) => i.to_string(),
        NewValue::Float(f) if f.is_nan() => "#nan".into(),
        NewValue::Float(f) if f.is_infinite() => if *f > 0.0 { "#inf" } else { "#-inf" }.into(),
        NewValue::Float(f) => format!("{f:?}"),
        NewValue::Bool(b) => if *b { "#true" } else { "#false" }.into(),
        NewValue::Null => "#null".into(),
        NewValue::Raw(r) => {
            let r = r.trim();
            let probe = if prop {
                format!("n k={r}")
            } else {
                format!("n {r}")
            };
            // Exactly one value: the entry ends where the probe does (a
            // comment, a `/-` entry or a line continuation after the value
            // would take the rest of the line with it).
            match crate::parse_kdl(&probe) {
                Ok(d)
                    if d.nodes().len() == 1
                        && d.nodes()[0].entries().len() == 1
                        && d.nodes()[0].children().is_none()
                        && span!(d.nodes()[0].entries()[0].span()).end == probe.len() =>
                {
                    r.to_string()
                }
                _ => return Err(format!("`{r}` is not one KDL value")),
            }
        }
    };
    Ok(s)
}

/// A property key or node name: bare when KDL reads it back as itself,
/// else quoted.
fn render_key(k: &str) -> Result<String, String> {
    if k.is_empty() {
        return Err("an empty name".into());
    }
    let bare = crate::parse_kdl(&format!("{k} {k}=1")).is_ok_and(|d| {
        d.nodes().len() == 1
            && d.nodes()[0].name().value() == k
            && d.nodes()[0].entries().len() == 1
            && d.nodes()[0].entries()[0]
                .name()
                .is_some_and(|n| n.value() == k)
    });
    Ok(if bare { k.to_string() } else { quote(k) })
}

/// The code points KDL v2 forbids in a document, besides the control
/// characters: the bidirectional controls and the byte order mark.
fn is_forbidden(c: char) -> bool {
    matches!(c as u32, 0x200E | 0x200F | 0x202A..=0x202E | 0x2066..=0x2069 | 0xFEFF)
}

/// A KDL v2 quoted string.
pub fn quote(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if c.is_control() || is_forbidden(c) => o.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "\
// a comment
format-version 1

device \"main\" board=\"b\" {   // trailing
    link \"usb\" serial=\"x\"
    jumper \"j\"; other 2
}

/-skipped 1
stepper \"x\" motor=\"main:X\" {
    rotation-distance 40 // mm
    microsteps 16
}
";

    fn o(t: &str) -> Vec<OutlineNode> {
        outline(t).unwrap()
    }

    #[test]
    fn outline_has_names_entries_and_spans() {
        let n = o(DOC);
        assert_eq!(n.len(), 3);
        assert_eq!(n[1].name, "device");
        let d = &n[1];
        assert_eq!(&DOC[d.name_span.start..d.name_span.end], "device");
        assert_eq!(d.args[0].value, Value::Str("main".into()));
        assert_eq!(d.props[0].key.as_deref(), Some("board"));
        assert_eq!(d.props[0].raw, "\"b\"");
        assert_eq!(
            &DOC[d.props[0].span.start..d.props[0].span.end],
            "board=\"b\""
        );
        let b = d.children_span.unwrap();
        assert!(DOC[b.start..b.end].starts_with('{') && DOC[b.start..b.end].ends_with('}'));
        assert_eq!(&DOC[d.span.start..d.span.end], &DOC[d.span.start..b.end]);
        let kids = d.children.as_ref().unwrap();
        assert_eq!(kids.len(), 3);
        assert_eq!(&DOC[kids[1].span.start..kids[1].span.end], "jumper \"j\"");
        assert_eq!(n[2].name, "stepper", "the slash-dashed node has no index");
        assert_eq!(n[0].children, None);
    }

    /// An entry's span ends at its last token: Setup's web page finds its
    /// own trailing comments (`// SETUP CHECK:`) right after it.
    #[test]
    fn an_entry_span_ends_before_a_trailing_comment() {
        let t = "h {\n    max-temp 275   // SETUP CHECK: x\n    e \"X\" t=\"low\" /* c */ // d\n    g #\"a // b\"#   // c\n}\n";
        let n = o(t);
        let kids = n[0].children.as_ref().unwrap();
        let end = |k: &OutlineNode| {
            k.args
                .iter()
                .chain(&k.props)
                .map(|e| e.span.end)
                .max()
                .unwrap()
        };
        assert!(t[end(&kids[0])..].starts_with("   // SETUP CHECK: x\n"));
        assert!(t[end(&kids[1])..].starts_with(" /* c */"));
        assert!(t[end(&kids[2])..].starts_with("   // c\n"));
    }

    #[test]
    fn set_prop_changes_only_its_bytes() {
        let t = apply(
            DOC,
            &[Edit::SetProp {
                node: vec![1],
                key: "board".into(),
                value: NewValue::Str("other".into()),
            }],
        )
        .unwrap();
        assert_eq!(t, DOC.replace("board=\"b\"", "board=\"other\""));
    }

    #[test]
    fn set_prop_adds_after_the_last_entry() {
        let t = apply(
            DOC,
            &[Edit::SetProp {
                node: vec![1, 0],
                key: "baud".into(),
                value: NewValue::Int(250000),
            }],
        )
        .unwrap();
        assert_eq!(t, DOC.replace("serial=\"x\"", "serial=\"x\" baud=250000"));
    }

    #[test]
    fn remove_prop_takes_its_space() {
        let t = apply(
            DOC,
            &[Edit::RemoveProp {
                node: vec![1, 0],
                key: "serial".into(),
            }],
        )
        .unwrap();
        assert_eq!(t, DOC.replace("link \"usb\" serial=\"x\"", "link \"usb\""));
        assert!(
            apply(
                DOC,
                &[Edit::RemoveProp {
                    node: vec![1, 0],
                    key: "nope".into()
                }]
            )
            .is_err()
        );
    }

    #[test]
    fn set_arg_replaces_or_appends() {
        let t = apply(
            DOC,
            &[Edit::SetArg {
                node: vec![2, 0],
                index: 0,
                value: NewValue::Raw("40.0".into()),
            }],
        )
        .unwrap();
        assert_eq!(
            t,
            DOC.replace("rotation-distance 40 //", "rotation-distance 40.0 //")
        );
        let t = apply(
            DOC,
            &[Edit::SetArg {
                node: vec![2, 1],
                index: 1,
                value: NewValue::Bool(true),
            }],
        )
        .unwrap();
        assert_eq!(t, DOC.replace("microsteps 16", "microsteps 16 #true"));
        assert!(
            apply(
                DOC,
                &[Edit::SetArg {
                    node: vec![2, 1],
                    index: 3,
                    value: NewValue::Null
                }]
            )
            .is_err()
        );
    }

    #[test]
    fn set_child_value_sets_or_adds() {
        let t = apply(
            DOC,
            &[Edit::SetChildValue {
                node: vec![2],
                child: "microsteps".into(),
                value: NewValue::Int(32),
            }],
        )
        .unwrap();
        assert_eq!(t, DOC.replace("microsteps 16", "microsteps 32"));
        let t = apply(
            DOC,
            &[Edit::SetChildValue {
                node: vec![2],
                child: "run-current".into(),
                value: NewValue::Float(0.58),
            }],
        )
        .unwrap();
        assert_eq!(
            t,
            DOC.replace("microsteps 16\n", "microsteps 16\n    run-current 0.58\n")
        );
    }

    #[test]
    fn add_node_takes_the_indentation_of_its_siblings() {
        let t = apply(
            DOC,
            &[Edit::AddNode {
                parent: vec![2],
                index: Some(0),
                text: "full-steps-per-rotation 200".into(),
            }],
        )
        .unwrap();
        assert_eq!(
            t,
            DOC.replace(
                "    rotation-distance",
                "    full-steps-per-rotation 200\n    rotation-distance"
            )
        );
        // A node with no block gets one.
        let t = apply(
            "a 1\nb 2\n",
            &[Edit::AddNode {
                parent: vec![0],
                index: None,
                text: "c {\n    d 1\n}".into(),
            }],
        )
        .unwrap();
        assert_eq!(t, "a 1 {\n    c {\n        d 1\n    }\n}\nb 2\n");
        // An empty block.
        let t = apply(
            "a {}\n",
            &[Edit::AddNode {
                parent: vec![0],
                index: None,
                text: "c 1".into(),
            }],
        )
        .unwrap();
        assert_eq!(t, "a {\n    c 1\n}\n");
        // The top level of an empty file.
        let t = apply(
            "",
            &[Edit::AddNode {
                parent: vec![],
                index: None,
                text: "format-version 1".into(),
            }],
        )
        .unwrap();
        assert_eq!(t, "format-version 1\n");
        // At the end of the top level, after a trailing comment.
        let t = apply(
            "a 1 // x\n",
            &[Edit::AddNode {
                parent: vec![],
                index: None,
                text: "b 2".into(),
            }],
        )
        .unwrap();
        assert_eq!(t, "a 1 // x\nb 2\n");
        assert!(
            apply(
                DOC,
                &[Edit::AddNode {
                    parent: vec![],
                    index: None,
                    text: "a 1\nb 2".into()
                }]
            )
            .is_err()
        );
    }

    #[test]
    fn remove_node_takes_its_line() {
        let t = apply(DOC, &[Edit::RemoveNode { node: vec![1, 0] }]).unwrap();
        assert_eq!(t, DOC.replace("    link \"usb\" serial=\"x\"\n", ""));
        // Two on a line: only the one.
        let t = apply(DOC, &[Edit::RemoveNode { node: vec![1, 1] }]).unwrap();
        assert_eq!(t, DOC.replace("jumper \"j\"; ", ""));
        let t = apply(DOC, &[Edit::RemoveNode { node: vec![1] }]).unwrap();
        assert!(!t.contains("device"));
        assert!(t.contains("// a comment\nformat-version 1\n\n\n/-skipped"));
    }

    #[test]
    fn move_node_reindents() {
        let t = apply(
            DOC,
            &[Edit::MoveNode {
                node: vec![2, 1],
                to_parent: vec![2],
                index: 0,
            }],
        )
        .unwrap();
        assert!(t.contains("{\n    microsteps 16\n    rotation-distance 40 // mm\n}"));
        // Out of its parent to the top level, before the device.
        let t = apply(
            DOC,
            &[Edit::MoveNode {
                node: vec![1, 0],
                to_parent: vec![],
                index: 1,
            }],
        )
        .unwrap();
        assert!(t.contains("format-version 1\n\nlink \"usb\" serial=\"x\"\ndevice"));
        // A later sibling's path is taken as before the move.
        let t = apply(
            DOC,
            &[Edit::MoveNode {
                node: vec![0],
                to_parent: vec![2],
                index: 0,
            }],
        )
        .unwrap();
        assert!(t.contains("stepper \"x\" motor=\"main:X\" {\n    format-version 1\n"));
        assert!(
            apply(
                DOC,
                &[Edit::MoveNode {
                    node: vec![1],
                    to_parent: vec![1, 0],
                    index: 0
                }]
            )
            .is_err()
        );
    }

    #[test]
    fn quote_escapes_what_kdl_forbids() {
        for c in [
            '\u{200e}', '\u{200f}', '\u{202a}', '\u{202e}', '\u{2066}', '\u{2069}', '\u{feff}',
            '\0',
        ] {
            let v = format!("a{c}b");
            let q = quote(&v);
            assert!(!q.contains(c), "{c:?} left as it is");
            let d = crate::parse_kdl(&format!("n {q}")).unwrap();
            let got = d.nodes()[0].entries()[0]
                .value()
                .as_string()
                .unwrap()
                .to_string();
            assert_eq!(got, v);
        }
    }

    #[test]
    fn values_are_quoted_and_checked() {
        assert_eq!(quote("a\"b\\c\n"), "\"a\\\"b\\\\c\\n\"");
        assert_eq!(render(&NewValue::Float(40.0), false).unwrap(), "40.0");
        assert_eq!(render(&NewValue::Bool(false), true).unwrap(), "#false");
        assert!(render(&NewValue::Raw("1 2".into()), false).is_err());
        assert!(render(&NewValue::Raw("{".into()), true).is_err());
        assert_eq!(render_key("motor").unwrap(), "motor");
        assert_eq!(render_key("has space").unwrap(), "\"has space\"");
        assert_eq!(render_key("#true").unwrap(), "\"#true\"");
    }

    #[test]
    fn a_raw_value_is_exactly_one_value() {
        // A comment, a line continuation or a `/-` entry after the value
        // would take the rest of the line with it.
        for raw in ["2 //", "1 \\", "2 /-3", "2 /* c */", "2;"] {
            assert!(render(&NewValue::Raw(raw.into()), true).is_err(), "{raw}");
            assert!(render(&NewValue::Raw(raw.into()), false).is_err(), "{raw}");
        }
        assert_eq!(
            render(&NewValue::Raw("(u8)2".into()), true).unwrap(),
            "(u8)2"
        );
        let t = "stepper \"x\" a=1 run-current=0.8\n";
        let e = Edit::SetProp {
            node: vec![0],
            key: "a".into(),
            value: NewValue::Raw("2 //".into()),
        };
        assert!(apply(t, &[e]).is_err());
    }

    #[test]
    fn an_add_into_a_block_of_comments_keeps_them() {
        let t = "a 1 {\n    // only a comment\n}\n";
        let add = Edit::AddNode {
            parent: vec![0],
            index: None,
            text: "n 1".into(),
        };
        assert_eq!(
            apply(t, &[add]).unwrap(),
            "a 1 {\n    // only a comment\n    n 1\n}\n"
        );
        let set = Edit::SetChildValue {
            node: vec![0],
            child: "zz".into(),
            value: NewValue::Int(2),
        };
        let r = apply("a {\n    /-x 1\n}\n", &[set]).unwrap();
        assert_eq!(r, "a {\n    /-x 1\n    zz 2\n}\n");
    }

    #[test]
    fn crlf_text_keeps_its_line_endings() {
        let t = "a 1\r\nb {\r\n    c 2\r\n}\r\n";
        let edits = [
            Edit::AddNode {
                parent: vec![1],
                index: None,
                text: "n 1 {\n  m 2\n}".into(),
            },
            Edit::AddNode {
                parent: vec![0],
                index: Some(0),
                text: "n 1".into(),
            },
            Edit::SetChildValue {
                node: vec![1, 0],
                child: "zz".into(),
                value: NewValue::Float(1.5),
            },
            Edit::MoveNode {
                node: vec![1],
                to_parent: vec![],
                index: 0,
            },
            Edit::AddNode {
                parent: vec![],
                index: None,
                text: "z 1".into(),
            },
        ];
        for e in edits {
            let r = apply(t, std::slice::from_ref(&e)).unwrap();
            assert!(!r.replace("\r\n", "").contains('\n'), "{e:?} -> {r:?}");
        }
    }

    /// Run `f` on a thread with the daemon's 2 MiB stack.
    #[allow(clippy::disallowed_methods)] // a plain thread, no virtual time
    fn small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(f)
            .unwrap()
            .join()
            .unwrap()
    }

    #[test]
    fn deep_text_at_every_entry_point_is_an_error_not_an_overflow() {
        let n = 20_000;
        let deep = format!("{}{}", "a{".repeat(n), "}".repeat(n));
        let chain = format!("a {}b", "/-".repeat(n));
        for bad in [deep, chain] {
            let b = bad.clone();
            assert!(small_stack(move || outline(&b).is_err()));
            let b = bad.clone();
            assert!(small_stack(move || apply(&b, &[]).is_err()));
            let b = bad.clone();
            assert!(small_stack(move || {
                apply(
                    "x 1\n",
                    &[Edit::AddNode {
                        parent: vec![],
                        index: None,
                        text: b,
                    }],
                )
                .is_err()
            }));
            let b = bad.clone();
            assert!(small_stack(move || {
                apply(
                    "x 1\n",
                    &[Edit::SetProp {
                        node: vec![0],
                        key: "k".into(),
                        value: NewValue::Raw(b),
                    }],
                )
                .is_err()
            }));
            let b = bad.clone();
            assert!(small_stack(move || render_key(&b).is_ok()));
        }
    }

    #[test]
    fn edits_on_text_that_does_not_parse_are_refused() {
        assert!(apply("a {", &[]).is_err());
        let e = outline("a {").unwrap_err();
        assert!(e.location.is_some());
    }
}
