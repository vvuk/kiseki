// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The merged tree of a layered document printed back as KDL, each line
//! with a `// file:line` comment of where it was written (`ks-printer
//! check --effective`, `docs/config.md` "Includes").
//!
//! The text is KDL v2 that parses to the same nodes and values: every
//! string value is quoted, numbers keep their kind (integer or float),
//! and a multi-line string is written as a raw multi-line string when it
//! can be (a macro body stays readable), else escaped on one line. What
//! KDL cannot hold literally (control characters, U+2028/U+2029, BOM,
//! direction marks) is always escaped.

use crate::SourceMap;
use kdl::{KdlEntry, KdlIdentifier, KdlNode, KdlValue};
use std::fmt::Write as _;
use std::path::Path;

/// A value to write in place of an entry's ([`Render::rewrite`]).
pub type Rewrite<'a> = dyn Fn(&[&str], &KdlNode, &KdlEntry, &Path) -> Option<KdlValue> + 'a;

/// How [`render`] names files and rewrites values.
pub struct Render<'a> {
    /// The files of the merged tree's spans.
    pub map: &'a SourceMap,
    /// A file as shown in the comments.
    pub show_file: &'a dyn Fn(&Path) -> String,
    /// A value to write in place of `entry`'s (a path relative to the file
    /// that wrote it, made relative to the printed text's directory):
    /// `parents` are the types of the enclosing nodes, outermost first,
    /// `file` the file that wrote the entry. `None` keeps the value.
    pub rewrite: &'a Rewrite<'a>,
}

/// `nodes` (a merged tree whose spans are in `r.map`'s offset space) as
/// KDL text, one node per line (a block's closing brace on its own), each
/// line with a comment naming the file and line of the node and of every
/// value on it written elsewhere.
pub fn render(nodes: &[KdlNode], r: &Render<'_>) -> String {
    let mut out = String::new();
    let mut parents = Vec::new();
    for n in nodes {
        node(&mut out, n, 0, &mut parents, r);
    }
    out
}

/// `n` as KDL on one line without comments: strings quoted, numbers as
/// KDL v2 writes them, a block inline (`a 1 { b 2; c }`). Messages and
/// generated text use it.
pub fn plain(n: &KdlNode) -> String {
    let mut s = ident(n.name().value());
    for e in n.entries() {
        s.push(' ');
        if let Some(k) = e.name() {
            s.push_str(&ident(k.value()));
            s.push('=');
        }
        match e.value() {
            KdlValue::String(v) => s.push_str(&quoted(v)),
            v => s.push_str(&v.to_string()),
        }
    }
    if let Some(c) = n.children() {
        let kids: Vec<String> = c.nodes().iter().map(plain).collect();
        if kids.is_empty() {
            s.push_str(" {}");
        } else {
            let _ = write!(s, " {{ {} }}", kids.join("; "));
        }
    }
    s
}

/// `file:line` of byte `offset`, and the file.
fn place(r: &Render<'_>, offset: usize) -> (String, usize) {
    match r.map.locate(offset) {
        Some((f, src, o)) => ((r.show_file)(f), crate::line_col(src, o).0),
        None => (String::new(), 0),
    }
}

fn node<'n>(
    out: &mut String,
    n: &'n KdlNode,
    depth: usize,
    parents: &mut Vec<&'n str>,
    r: &Render<'_>,
) {
    let pad = "    ".repeat(depth);
    let (file, line) = place(r, n.span().offset());
    let mut text = format!("{pad}{}", ident(n.name().value()));
    let mut extra = Vec::new();
    let mut arg = 0;
    for e in n.entries() {
        let (ef, el) = place(r, e.span().offset());
        let writer = r
            .map
            .locate(e.span().offset())
            .map_or(Path::new(""), |l| l.0);
        let rewritten = (r.rewrite)(parents, n, e, writer);
        let v = rewritten.as_ref().unwrap_or(e.value());
        let what = match e.name() {
            Some(k) => {
                let _ = write!(text, " {}={}", ident(k.value()), value(v, depth));
                format!("{}=", k.value())
            }
            None => {
                arg += 1;
                let _ = write!(text, " {}", value(v, depth));
                format!("argument {arg}")
            }
        };
        if (ef.as_str(), el) != (file.as_str(), line) {
            extra.push(format!("{what} {ef}:{el}"));
        }
        if rewritten.is_some() {
            extra.push(format!(
                "{what} rewritten from {} (relative to {ef})",
                // One line: this is inside a comment.
                e.value()
                    .as_string()
                    .map_or_else(|| e.value().to_string(), quoted)
            ));
        }
    }
    let kids = n.children();
    if kids.is_some() {
        text.push_str(" {");
    }
    let mut comment = format!("{file}:{line}");
    for x in extra {
        comment.push_str(", ");
        comment.push_str(&x);
    }
    // A multi-line string ends the line inside it: the comment goes on the
    // node's first line, before it.
    if text.contains('\n') {
        let _ = writeln!(out, "{pad}// {comment}");
        let _ = writeln!(out, "{text}");
    } else {
        let _ = writeln!(out, "{text}  // {comment}");
    }
    if let Some(c) = kids {
        parents.push(n.name().value());
        for k in c.nodes() {
            node(out, k, depth + 1, parents, r);
        }
        parents.pop();
        let _ = writeln!(out, "{pad}}}");
    }
}

/// A node name or property key: bare when KDL allows it, else quoted
/// (`kdl`'s own quoting does not escape what a document may not hold).
fn ident(s: &str) -> String {
    let bare = KdlIdentifier::from(s).to_string();
    if bare == s && !s.chars().any(needs_escape) {
        bare
    } else {
        quoted(s)
    }
}

/// A value: strings always quoted (a multi-line one as a raw multi-line
/// string where it can be), numbers and keywords as KDL v2 writes them.
fn value(v: &KdlValue, depth: usize) -> String {
    match v {
        KdlValue::String(s) => string(s, depth),
        // Integers and floats keep their kind; `kdl` writes `#inf`,
        // `#nan`, `1e-7`, `40.0`.
        v => v.to_string(),
    }
}

fn string(s: &str, depth: usize) -> String {
    if s.contains('\n') && multi_line_ok(s) {
        // KDL v2: the first newline and the last line's indentation are
        // not part of the value; every other line carries that indentation.
        let pad = "    ".repeat(depth + 1);
        let mut t = String::from("#\"\"\"\n");
        for l in s.split('\n') {
            if !l.is_empty() {
                t.push_str(&pad);
                t.push_str(l);
            }
            t.push('\n');
        }
        t.push_str(&pad);
        t.push_str("\"\"\"#");
        return t;
    }
    quoted(s)
}

/// `s` as a quoted string on one line.
fn quoted(s: &str) -> String {
    let mut t = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => t.push_str("\\\\"),
            '"' => t.push_str("\\\""),
            '\n' => t.push_str("\\n"),
            '\r' => t.push_str("\\r"),
            '\t' => t.push_str("\\t"),
            c if needs_escape(c) => {
                let _ = write!(t, "\\u{{{:x}}}", c as u32);
            }
            c => t.push(c),
        }
    }
    t.push('"');
    t
}

/// Whether `c` cannot stand literally in a quoted string: a control
/// character, a KDL newline (U+2028 and U+2029 too) or a code point KDL v2
/// does not allow in a document.
fn needs_escape(c: char) -> bool {
    c.is_control()
        || matches!(c as u32, 0x200E | 0x200F | 0x2028..=0x202E | 0x2066..=0x2069 | 0xFEFF)
}

/// Whether `s` can be written as a raw multi-line string: no character
/// that would need an escape, no `"""#` that would end it, and no line
/// that is only whitespace (such a line reads back empty).
fn multi_line_ok(s: &str) -> bool {
    !s.contains("\"\"\"#")
        && !s.chars().any(|c| needs_escape(c) && c != '\n' && c != '\t')
        && s.split('\n')
            .all(|l| l.is_empty() || !l.chars().all(char::is_whitespace))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SourceMap;
    use std::path::Path;

    fn round_trip(src: &str) -> (String, kdl::KdlDocument) {
        let mut map = SourceMap::new();
        let doc = map.parse(Path::new("a.kdl"), src).unwrap();
        let text = render(
            doc.nodes(),
            &Render {
                map: &map,
                show_file: &|f| f.display().to_string(),
                rewrite: &|_, _, _, _| None,
            },
        );
        let back = kdl::KdlDocument::parse_v2(&text).unwrap_or_else(|e| panic!("{text}\n{e:?}"));
        (text, back)
    }

    fn strip(d: &kdl::KdlDocument) -> Vec<String> {
        // Values and structure only.
        fn walk(n: &[KdlNode], depth: usize, out: &mut Vec<String>) {
            for n in n {
                let e: Vec<String> = n
                    .entries()
                    .iter()
                    .map(|e| format!("{:?}={:?}", e.name().map(|k| k.value()), e.value()))
                    .collect();
                out.push(format!(
                    "{depth} {} {e:?} {}",
                    n.name().value(),
                    n.children().is_some()
                ));
                if let Some(c) = n.children() {
                    walk(c.nodes(), depth + 1, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(d.nodes(), 0, &mut out);
        out
    }

    /// What KDL cannot hold literally (in a value, a multi-line value, a
    /// node name, a property key) is escaped and reads back the same.
    #[test]
    fn code_points_kdl_cannot_hold_are_escaped() {
        let bad = [
            "1", "8", "b", "c", "d", "7f", "85", "200e", "200f", "2028", "2029", "202a", "202e",
            "2066", "2069", "feff",
        ];
        for c in bad {
            let u = format!("\\u{{{c}}}");
            for src in [
                format!("a \"x{u}y\"\n"),
                format!("a \"l1\\nl2{u}x\"\n"),
                format!("\"a{u}b\" 1\n"),
                format!("a \"k{u}\"=1\n"),
                format!("\"a{u}b\\nc\"\n"),
            ] {
                let mut map = SourceMap::new();
                let doc = map.parse(Path::new("a.kdl"), &src).unwrap();
                let (text, back) = round_trip(&src);
                assert_eq!(strip(&doc), strip(&back), "{src:?}: {text:?}");
            }
        }
    }

    /// The printed text parses back to the same nodes and values, with a
    /// `file:line` comment on each line.
    #[test]
    fn printed_text_parses_back_to_the_same_values() {
        let src = "a \"x\" 1 2.5 #true #null k=\"v w\" {\n    b 0x2a 1e-7 \"quote \\\" back \\\\\"\n    c {}\n    m #\"\"\"\n        G28\n          G1 X1\n\n        M117 \"done\"\n        \"\"\"#\n    t \"tab\\there\\n  \\n\" r=\"\\u{feff}\"\n}\nweird-name\n\"two words\" bare-ok\n";
        let mut map = SourceMap::new();
        let doc = map.parse(Path::new("a.kdl"), src).unwrap();
        let (text, back) = round_trip(src);
        assert_eq!(strip(&doc), strip(&back), "{text}");
        assert!(
            text.contains("a \"x\" 1 2.5 #true #null k=\"v w\" {  // a.kdl:1"),
            "{text}"
        );
        assert!(
            text.contains("    // a.kdl:4\n    m #\"\"\"\n        G28\n          G1 X1\n\n"),
            "{text}"
        );
        assert!(
            text.contains("\"two words\" \"bare-ok\"  // a.kdl:13"),
            "{text}"
        );
    }
}
