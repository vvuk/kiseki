// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Shared KDL v2 machinery for Kiseki's strict files: board definitions
//! (`kiseki-board`) and printer configs (`kiseki-config`).
//!
//! Both formats have the same rules: a closed vocabulary (unknown nodes and
//! properties are errors, with a "did you mean" hint), every problem
//! reported with file, line and column, and layering of files by
//! **whole-node replacement** (same type and name replaces the earlier node
//! whole) plus explicit `remove "<type>" "<name>"` (removing something that
//! does not exist is an error). See `docs/board-definition.md`, "Basing one
//! board on another", and `docs/config.md`.
//!
//! * [`Diagnostic`], [`Error`]: problems with location and help.
//! * [`Ctx`]: collects diagnostics for one file.
//! * [`parse_document`]: depth check, then KDL v2 parse.
//! * shape and value helpers ([`shape`], [`arg`], [`req`], [`v_str`], ...).
//! * [`suggest`]: closest candidate for a misspelt word.
//! * [`Keyed`], [`check_duplicates`], [`apply_layer`]: the replace/remove
//!   rules over any node type.
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use kdl::{KdlDocument, KdlEntry, KdlNode, KdlValue};
use std::fmt;
use std::path::{Path, PathBuf};

pub use kdl;

// ------------------------------------------------------------------ errors

/// One problem in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// The file the problem is in.
    pub file: PathBuf,
    /// 1-based line and column, if the problem has a location.
    pub location: Option<(usize, usize)>,
    /// What is wrong.
    pub message: String,
    /// How to fix it.
    pub help: Option<String>,
}

impl Diagnostic {
    /// A problem at byte `offset` of `src` (the text of `file`).
    pub fn at(
        file: &Path,
        src: &str,
        offset: usize,
        message: String,
        help: Option<String>,
    ) -> Self {
        Diagnostic {
            file: file.to_path_buf(),
            location: Some(line_col(src, offset)),
            message,
            help,
        }
    }

    /// A problem with the file as a whole.
    pub fn file(file: &Path, message: String, help: Option<String>) -> Self {
        Diagnostic {
            file: file.to_path_buf(),
            location: None,
            message,
            help,
        }
    }
}

/// 1-based line and column (in characters) of byte `offset` in `src`.
pub fn line_col(src: &str, offset: usize) -> (usize, usize) {
    let mut off = offset.min(src.len());
    while !src.is_char_boundary(off) {
        off -= 1;
    }
    let before = &src[..off];
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, col)
}

/// Whether a diagnostic stops the load or only warns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// The load went on.
    Warning,
    /// The load failed.
    Error,
}

impl Severity {
    /// The word in the line.
    pub fn label(self) -> &'static str {
        match self {
            Severity::Warning => "warning",
            Severity::Error => "error",
        }
    }
}

impl Diagnostic {
    /// The diagnostic as one or two lines: the location bold, the severity
    /// in its colour, the message, and the help indented under it
    /// (`docs/development.md`, "CLI messages"). Plain styles give the
    /// text [`fmt::Display`] gives.
    pub fn render(&self, severity: Severity, styles: kiseki_style::Styles) -> String {
        let mut at = self.file.display().to_string();
        if let Some((l, c)) = self.location {
            at.push_str(&format!(":{l}:{c}"));
        }
        let word = severity.label();
        let word = match severity {
            Severity::Warning => styles.warn(word),
            Severity::Error => styles.error(word),
        };
        let mut s = format!("{}: {word}: {}", styles.bold(&at), self.message);
        if let Some(h) = &self.help {
            s.push_str(&format!("\n  help: {h}"));
        }
        s
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.render(Severity::Error, kiseki_style::Styles::plain()))
    }
}

/// All problems found while loading a file (and the files it includes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(pub Vec<Diagnostic>);

impl Error {
    /// Every diagnostic, one per line ([`Diagnostic::render`]).
    pub fn render(&self, severity: Severity, styles: kiseki_style::Styles) -> String {
        self.0
            .iter()
            .map(|d| d.render(severity, styles))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A blank line between diagnostics, as before the render split (the
        // program prints them one per line; logs keep the separation).
        f.write_str(
            &self
                .0
                .iter()
                .map(|d| d.render(Severity::Error, kiseki_style::Styles::plain()))
                .collect::<Vec<_>>()
                .join("\n\n"),
        )
    }
}

impl std::error::Error for Error {}

/// Where a node was defined.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Origin {
    /// File.
    pub file: PathBuf,
    /// 1-based line.
    pub line: usize,
    /// 1-based column.
    pub column: usize,
}

impl Origin {
    /// The origin of byte `offset` of `src` in `file`.
    pub fn new(file: &Path, src: &str, offset: usize) -> Self {
        let (line, column) = line_col(src, offset);
        Origin {
            file: file.to_path_buf(),
            line,
            column,
        }
    }

    /// A diagnostic at this origin.
    pub fn diag(&self, message: String, help: Option<String>) -> Diagnostic {
        Diagnostic {
            file: self.file.clone(),
            location: Some((self.line, self.column)),
            message,
            help,
        }
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.file.display(), self.line, self.column)
    }
}

/// Collects diagnostics for one file.
#[derive(Debug)]
pub struct Ctx<'s> {
    /// The file.
    pub file: &'s Path,
    /// Its text.
    pub src: &'s str,
    /// Problems found so far.
    pub errors: Vec<Diagnostic>,
}

impl<'s> Ctx<'s> {
    /// New context for `file` with text `src`.
    pub fn new(file: &'s Path, src: &'s str) -> Self {
        Ctx {
            file,
            src,
            errors: Vec::new(),
        }
    }

    /// Report a problem at `offset`.
    pub fn err(&mut self, offset: usize, message: impl Into<String>) {
        self.err_help(offset, message, None::<String>);
    }

    /// Report a problem at `offset` with a hint.
    pub fn err_help(
        &mut self,
        offset: usize,
        message: impl Into<String>,
        help: Option<impl Into<String>>,
    ) {
        self.errors.push(Diagnostic::at(
            self.file,
            self.src,
            offset,
            message.into(),
            help.map(Into::into),
        ));
    }

    /// The origin of `offset`.
    pub fn origin(&self, offset: usize) -> Origin {
        Origin::new(self.file, self.src, offset)
    }
}

// ------------------------------------------------------------------ parse

/// Maximum `{` nesting accepted. The kdl crate's parser is recursive and
/// overflows the stack on very deep input, so this is checked before parsing.
pub const MAX_DEPTH: usize = 32;

/// Returns the offset of the first `{` (or nested `/*`) deeper than
/// [`MAX_DEPTH`]. Skips quoted strings and comments; braces inside raw
/// strings are counted, which can only make the check stricter.
pub fn too_deep(src: &str) -> Option<usize> {
    let b = src.as_bytes();
    let (mut i, mut depth, mut comment) = (0usize, 0usize, 0usize);
    while i < b.len() {
        let two = b.get(i..i + 2);
        if comment > 0 {
            if two == Some(b"*/") {
                comment -= 1;
                i += 2;
                continue;
            }
            if two == Some(b"/*") {
                comment += 1;
                if comment > MAX_DEPTH {
                    return Some(i);
                }
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        match b[i] {
            // Multi-line string: to the closing `"""`.
            b'"' if b.get(i..i + 3) == Some(b"\"\"\"") => {
                i += 3;
                while i < b.len() && b.get(i..i + 3) != Some(b"\"\"\"") {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 2;
            }
            // Raw string `#"..."#`, `##"""..."""##`: to the quote and as many
            // hashes (a hash elsewhere is not KDL syntax worth counting).
            b'#' if matches!(b.get(i + 1), Some(b'#' | b'"')) => {
                let hashes = b[i..].iter().take_while(|c| **c == b'#').count();
                if b.get(i + hashes) == Some(&b'"') {
                    let mut close = vec![b'"'];
                    close.extend(std::iter::repeat_n(b'#', hashes));
                    i += hashes + 1;
                    while i < b.len() && b.get(i..i + close.len()) != Some(&close[..]) {
                        i += 1;
                    }
                    i += close.len() - 1;
                } else {
                    i += hashes - 1;
                }
            }
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'/' if two == Some(b"//") => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if two == Some(b"/*") => {
                comment = 1;
                i += 1;
            }
            b'{' => {
                depth += 1;
                if depth > MAX_DEPTH {
                    return Some(i);
                }
            }
            b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    None
}

/// Parse `ctx.src` as KDL v2 after the depth check; syntax errors go to
/// `ctx` and give `None`.
pub fn parse_document(ctx: &mut Ctx<'_>) -> Option<KdlDocument> {
    if let Some(off) = too_deep(ctx.src) {
        ctx.err(off, format!("nesting deeper than {MAX_DEPTH} levels"));
        return None;
    }
    match KdlDocument::parse_v2(ctx.src) {
        Ok(d) => Some(d),
        Err(e) => {
            for d in e.diagnostics {
                let msg = d
                    .message
                    .clone()
                    .unwrap_or_else(|| "KDL syntax error".into());
                ctx.err_help(d.span.offset(), format!("KDL v2 syntax: {msg}"), d.help);
            }
            None
        }
    }
}

// ------------------------------------------------------------------ suggestions

/// Edit distance (insert, delete, substitute; adjacent swap counts 1).
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, v) in d[0].iter_mut().enumerate() {
        *v = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut v = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = v;
        }
    }
    d[a.len()][b.len()]
}

/// The candidate closest to `word`, if it is close enough to be a likely
/// typo (distance at most a third of the longer word, at least 1; or equal
/// ignoring case and `-`/`_`).
pub fn suggest<'a>(word: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let norm = |s: &str| s.to_lowercase().replace('_', "-");
    let w = norm(word);
    let mut best: Option<(usize, &str)> = None;
    for c in candidates {
        if c == word {
            continue;
        }
        let d = if norm(c) == w {
            0
        } else {
            edit_distance(&w, &norm(c))
        };
        let limit = (w.chars().count().max(c.chars().count()) / 3).max(1);
        if d <= limit && best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, c));
        }
    }
    best.map(|(_, c)| c)
}

/// " (did you mean `x`?)" or "".
pub fn did_you_mean<'a>(word: &str, candidates: impl IntoIterator<Item = &'a str>) -> String {
    suggest(word, candidates).map_or(String::new(), |s| format!("did you mean `{s}`? "))
}

// ------------------------------------------------------------------ shape

/// Checks argument count (`max_args`, `usize::MAX` = don't check), that every
/// property is in `props` and appears once, and whether children are allowed.
/// Type annotations are refused.
pub fn shape(ctx: &mut Ctx<'_>, node: &KdlNode, max_args: usize, props: &[&str], children: bool) {
    let what = node.name().value();
    let mut seen: Vec<&str> = Vec::new();
    let mut nargs = 0usize;
    for e in node.entries() {
        let off = e.span().offset();
        if e.ty().is_some() {
            ctx.err(off, "type annotations are not used in this file format");
        }
        match e.name() {
            None => {
                nargs += 1;
                if max_args != usize::MAX && nargs > max_args {
                    ctx.err(
                        off,
                        format!(
                            "`{what}` takes {max_args} argument{}",
                            if max_args == 1 { "" } else { "s" }
                        ),
                    );
                }
            }
            Some(k) => {
                let k = k.value();
                if !props.contains(&k) {
                    let help = if props.is_empty() {
                        format!("`{what}` takes no properties")
                    } else {
                        format!(
                            "{}`{what}` properties are: {}",
                            did_you_mean(k, props.iter().copied()),
                            props.join(", ")
                        )
                    };
                    ctx.err_help(
                        off,
                        format!("unknown property `{k}` on `{what}`"),
                        Some(help),
                    );
                } else if seen.contains(&k) {
                    ctx.err(off, format!("duplicate property `{k}`"));
                } else {
                    seen.push(k);
                }
            }
        }
    }
    if !children && node.children().is_some_and(|c| !c.nodes().is_empty()) {
        ctx.err(node.span().offset(), format!("`{what}` takes no children"));
    }
}

/// The child nodes of `node` (empty without a block).
pub fn children(node: &KdlNode) -> &[KdlNode] {
    node.children().map_or(&[], |c| c.nodes())
}

/// Report an unknown child node, with a suggestion from `allowed`
/// (comma-separated names).
pub fn unknown_child(ctx: &mut Ctx<'_>, parent: &str, child: &KdlNode, allowed: &str) {
    let name = child.name().value();
    ctx.err_help(
        child.name().span().offset(),
        format!("unknown node `{name}` in `{parent}`"),
        Some(format!(
            "{}`{parent}` children are: {allowed}",
            did_you_mean(name, allowed.split(", "))
        )),
    );
}

/// Reports a child that appears more than once, returns true if it is new.
pub fn once(ctx: &mut Ctx<'_>, seen: &mut Vec<String>, child: &KdlNode) -> bool {
    let n = child.name().value().to_string();
    if seen.contains(&n) {
        ctx.err(child.span().offset(), format!("duplicate `{n}`"));
        false
    } else {
        seen.push(n);
        true
    }
}

/// Report a missing required child.
pub fn missing(ctx: &mut Ctx<'_>, node: &KdlNode, child: &str) {
    ctx.err(
        node.span().offset(),
        format!("`{}` needs a `{child}` child", node.name().value()),
    );
}

// ------------------------------------------------------------------ values

/// Argument `i`; reports when absent.
pub fn arg<'a>(ctx: &mut Ctx<'_>, node: &'a KdlNode, i: usize, what: &str) -> Option<&'a KdlEntry> {
    let e = node.entries().iter().filter(|e| e.name().is_none()).nth(i);
    if e.is_none() {
        ctx.err(
            node.span().offset(),
            format!(
                "`{}` needs {what} as argument {}",
                node.name().value(),
                i + 1
            ),
        );
    }
    e
}

/// Every argument (unnamed entry).
pub fn args(node: &KdlNode) -> impl Iterator<Item = &KdlEntry> {
    node.entries().iter().filter(|e| e.name().is_none())
}

/// Property `key`, if present.
pub fn prop<'a>(node: &'a KdlNode, key: &str) -> Option<&'a KdlEntry> {
    node.entries()
        .iter()
        .find(|e| e.name().is_some_and(|n| n.value() == key))
}

/// Property `key`; reports when absent.
pub fn req<'a>(ctx: &mut Ctx<'_>, node: &'a KdlNode, key: &str) -> Option<&'a KdlEntry> {
    let e = prop(node, key);
    if e.is_none() {
        ctx.err(
            node.span().offset(),
            format!("`{}` needs the property `{key}=`", node.name().value()),
        );
    }
    e
}

/// A string value.
pub fn v_str(ctx: &mut Ctx<'_>, e: &KdlEntry) -> Option<String> {
    match e.value() {
        KdlValue::String(s) => Some(s.clone()),
        v => {
            ctx.err(e.span().offset(), format!("expected a string, found `{v}`"));
            None
        }
    }
}

/// An integer value in `T`'s range.
pub fn v_int<T: TryFrom<i128>>(ctx: &mut Ctx<'_>, e: &KdlEntry) -> Option<T> {
    match e.value() {
        KdlValue::Integer(i) => match T::try_from(*i) {
            Ok(v) => Some(v),
            Err(_) => {
                ctx.err(e.span().offset(), format!("{i} is out of range here"));
                None
            }
        },
        v => {
            ctx.err(
                e.span().offset(),
                format!("expected an integer, found `{v}`"),
            );
            None
        }
    }
}

/// A positive `u32`.
pub fn v_pos_u32(ctx: &mut Ctx<'_>, e: &KdlEntry) -> Option<u32> {
    let v = v_int::<u32>(ctx, e)?;
    if v == 0 {
        ctx.err(e.span().offset(), "must be positive, not 0");
        return None;
    }
    Some(v)
}

/// A number (integer or float; `#nan` and `#inf` pass, see [`v_finite`]).
pub fn v_f64(ctx: &mut Ctx<'_>, e: &KdlEntry) -> Option<f64> {
    match e.value() {
        KdlValue::Float(f) => Some(*f),
        #[allow(clippy::cast_precision_loss)]
        KdlValue::Integer(i) => Some(*i as f64),
        v => {
            ctx.err(e.span().offset(), format!("expected a number, found `{v}`"));
            None
        }
    }
}

/// A finite number.
pub fn v_finite(ctx: &mut Ctx<'_>, e: &KdlEntry) -> Option<f64> {
    let v = v_f64(ctx, e)?;
    if !v.is_finite() {
        ctx.err(
            e.span().offset(),
            format!("expected a finite number, found `{v}`"),
        );
        return None;
    }
    Some(v)
}

/// A boolean.
pub fn v_bool(ctx: &mut Ctx<'_>, e: &KdlEntry) -> Option<bool> {
    match e.value() {
        KdlValue::Bool(b) => Some(*b),
        v => {
            ctx.err_help(
                e.span().offset(),
                format!("expected #true or #false, found `{v}`"),
                Some("KDL v2 booleans are written `#true` / `#false`"),
            );
            None
        }
    }
}

/// String argument `i`.
pub fn str_arg(ctx: &mut Ctx<'_>, node: &KdlNode, i: usize, what: &str) -> Option<String> {
    let e = arg(ctx, node, i, what)?;
    v_str(ctx, e)
}

/// Required string property.
pub fn req_str(ctx: &mut Ctx<'_>, node: &KdlNode, key: &str) -> Option<String> {
    let e = req(ctx, node, key)?;
    v_str(ctx, e)
}

/// `Some(None)` if absent, `None` on a bad value.
pub fn opt_str(ctx: &mut Ctx<'_>, node: &KdlNode, key: &str) -> Option<Option<String>> {
    match prop(node, key) {
        None => Some(None),
        Some(e) => v_str(ctx, e).map(Some),
    }
}

/// Optional boolean property, `false` when absent; `None` on a bad value.
pub fn opt_bool(ctx: &mut Ctx<'_>, node: &KdlNode, key: &str) -> Option<bool> {
    match prop(node, key) {
        None => Some(false),
        Some(e) => v_bool(ctx, e),
    }
}

/// A single-argument child value (`name "..."`).
pub fn child_str(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<String> {
    shape(ctx, c, 1, &[], false);
    str_arg(ctx, c, 0, "a string")
}

/// A single-number child value (`max-velocity 300`).
pub fn child_f64(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<f64> {
    shape(ctx, c, 1, &[], false);
    let e = arg(ctx, c, 0, "a number")?;
    v_finite(ctx, e)
}

/// A single-number child value in `lo..=hi` (`max-velocity 300`).
pub fn ranged(ctx: &mut Ctx<'_>, c: &KdlNode, lo: f64, hi: f64) -> Option<f64> {
    let v = child_f64(ctx, c)?;
    if !(lo..=hi).contains(&v) {
        ctx.err(
            c.span().offset(),
            format!("`{}` {v} is outside {lo}..={hi}", c.name().value()),
        );
        return None;
    }
    Some(v)
}

/// As [`ranged`], and not 0: for a value where 0 has no meaning (a speed,
/// a tolerance that must be reachable). 0 elsewhere is the caller's call.
pub fn ranged_nonzero(ctx: &mut Ctx<'_>, c: &KdlNode, lo: f64, hi: f64) -> Option<f64> {
    let v = child_f64(ctx, c)?;
    // One message for both refusals, so an out-of-range value also says
    // that 0 is refused.
    if !(lo..=hi).contains(&v) || v == 0.0 {
        ctx.err(
            c.span().offset(),
            format!(
                "`{}` {v} is outside {lo}..={hi} (and not 0)",
                c.name().value()
            ),
        );
        return None;
    }
    Some(v)
}

/// Names may not contain `.`, `:` or `@`, which the reference syntax uses,
/// nor `"` or a control character: a name is part of an API object id
/// (`heaters.bed`) and of a macro name (`printer.heaters.bed.temp`),
/// where a `.` would split it and a quote or control character could not
/// be written (`docs/api-object-model-proposal.md` section 3.1).
pub fn name_arg(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<String> {
    let e = arg(ctx, node, 0, "a name")?;
    let s = v_str(ctx, e)?;
    if s.is_empty() || s.contains(['.', ':', '@', '"']) || s.chars().any(char::is_control) {
        ctx.err_help(
            e.span().offset(),
            format!("invalid name `{}`", s.escape_debug()),
            Some(
                "names are non-empty and may not contain `.`, `:`, `@`, `\"` or control characters",
            ),
        );
        return None;
    }
    Some(s)
}

/// Parses the enum value of `e` from `options`.
pub fn v_enum<T: Copy>(ctx: &mut Ctx<'_>, e: &KdlEntry, options: &[(&str, T)]) -> Option<T> {
    let s = v_str(ctx, e)?;
    let found = options.iter().find(|(k, _)| *k == s).map(|(_, v)| *v);
    if found.is_none() {
        let names: Vec<String> = options.iter().map(|(k, _)| format!("\"{k}\"")).collect();
        ctx.err_help(
            e.span().offset(),
            format!("unknown value \"{s}\""),
            Some(format!(
                "{}expected one of {}",
                did_you_mean(&s, options.iter().map(|(k, _)| *k)),
                names.join(", ")
            )),
        );
    }
    found
}

// ------------------------------------------------------------------ layering

/// A top-level node identity for the replace/remove rules: its type and,
/// for named nodes, its name (`None` for singleton nodes such as `board`).
pub trait Keyed {
    /// Node type.
    fn ty(&self) -> &str;
    /// Node name.
    fn name(&self) -> Option<&str>;
    /// Byte offset in its file (for duplicate reports).
    fn offset(&self) -> usize;
}

/// `remove "<type>" "<name>"`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remove {
    /// Node type.
    pub ty: String,
    /// Node name.
    pub name: String,
    /// Byte offset of the `remove` node.
    pub offset: usize,
}

/// Parse a `remove "<type>" "<name>"` node, allowed for `named_types`.
pub fn parse_remove(ctx: &mut Ctx<'_>, node: &KdlNode, named_types: &[&str]) -> Option<Remove> {
    shape(ctx, node, 2, &[], false);
    let t = str_arg(ctx, node, 0, "the node type");
    let n = str_arg(ctx, node, 1, "the node name");
    let (t, n) = (t?, n?);
    if named_types.contains(&t.as_str()) {
        Some(Remove {
            ty: t,
            name: n,
            offset: node.span().offset(),
        })
    } else {
        ctx.err_help(
            node.span().offset(),
            format!("cannot remove nodes of type `{t}`"),
            Some(format!(
                "{}only named nodes can be removed: {}",
                did_you_mean(&t, named_types.iter().copied()),
                named_types.join(", ")
            )),
        );
        None
    }
}

/// Within one file: no (type, name) twice, and nothing both defined and
/// removed.
pub fn check_duplicates<T: Keyed>(ctx: &mut Ctx<'_>, items: &[T], removes: &[Remove]) {
    let mut keys: Vec<(String, Option<String>)> = Vec::new();
    for it in items {
        let k = (it.ty().to_string(), it.name().map(str::to_string));
        if keys.contains(&k) {
            let what = it
                .name()
                .map_or(it.ty().to_string(), |n| format!("{} \"{n}\"", it.ty()));
            ctx.err(it.offset(), format!("duplicate {what} in this file"));
        } else {
            keys.push(k);
        }
    }
    for r in removes {
        if keys.contains(&(r.ty.clone(), Some(r.name.clone()))) {
            ctx.err(
                r.offset,
                format!(
                    "{} \"{}\" is both defined and removed in this file",
                    r.ty, r.name
                ),
            );
        }
    }
}

/// Apply one file on top of `result` (the resolved earlier layers): first
/// its removes (an error if the node does not exist below), then its items
/// (same type and name replaces the earlier node whole, keeping its
/// position; new ones are appended in file order). `item_of` maps a placed
/// value back to its key.
pub fn apply_layer<T, P: Keyed>(
    ctx: &mut Ctx<'_>,
    result: &mut Vec<P>,
    removes: &[Remove],
    items: Vec<T>,
    place: impl Fn(T) -> P,
    what_below: &str,
) {
    for r in removes {
        let pos = result
            .iter()
            .position(|p| p.ty() == r.ty && p.name() == Some(r.name.as_str()));
        match pos {
            Some(i) => {
                result.remove(i);
            }
            None => ctx.err_help(
                r.offset,
                format!(
                    "cannot remove {} \"{}\": {what_below} has no such node",
                    r.ty, r.name
                ),
                Some(format!(
                    "a stale `remove` usually means {what_below} changed; delete this line"
                )),
            ),
        }
    }
    for item in items {
        let placed = place(item);
        let pos = result
            .iter()
            .position(|p| p.ty() == placed.ty() && p.name() == placed.name());
        match pos {
            Some(i) => result[i] = placed,
            None => result.push(placed),
        }
    }
}

// ------------------------------------------------------------------ namespace

/// `word` with its indefinite article (`a fan`, `an axis`, `an MCU pin`).
pub fn a_kind(word: &str) -> String {
    // `u` words pronounced "you" (`uart-bus`, `usb`) take "a".
    let an = word.starts_with(['a', 'e', 'i', 'o', 'M'])
        || (word.starts_with('u') && !["uart", "usb", "uni"].iter().any(|p| word.starts_with(p)));
    format!("{} {word}", if an { "an" } else { "a" })
}

/// One named node of a resolved file set, for [`check_namespace`].
#[derive(Clone, Debug)]
pub struct NamedNode<'a> {
    /// Node type (`stepper`, `header`, ...).
    pub ty: &'a str,
    /// Node name.
    pub name: &'a str,
    /// Where it is defined.
    pub origin: &'a Origin,
}

/// One namespace per board file and per printer config (user decision
/// 2026-12-02): every named node's name is unique across all node types,
/// after layering (a replace of the same type and name is one node). A
/// name that `reserved` claims (an MCU pin name in a board) is refused
/// too. `scope` names the namespace in the help (`"board"`, `"printer
/// config"`). Each clash is reported once, at the later node, naming both.
pub fn check_namespace(
    nodes: &[NamedNode<'_>],
    scope: &str,
    reserved: impl Fn(&str) -> Option<String>,
) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for (i, n) in nodes.iter().enumerate() {
        if let Some(what) = reserved(n.name) {
            out.push(n.origin.diag(
                format!("{} name `{}` is {what}", n.ty, n.name),
                Some(format!(
                    "names are unique within a {scope}; choose another name"
                )),
            ));
            continue;
        }
        if let Some(prev) = nodes[..i].iter().find(|p| p.name == n.name) {
            out.push(n.origin.diag(
                format!(
                    "name `{}` is used twice: {} \"{}\" at {} and {} \"{}\" here",
                    n.name, prev.ty, prev.name, prev.origin, n.ty, n.name
                ),
                Some(format!(
                    "every named node of a {scope} shares one namespace; rename one of them"
                )),
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn error_display_separates_diagnostics_with_a_blank_line() {
        let d = |m: &str| Diagnostic::file(Path::new("p.kdl"), m.into(), None);
        let e = Error(vec![d("first"), d("second")]);
        assert_eq!(e.to_string(), "p.kdl: error: first\n\np.kdl: error: second");
    }

    #[test]
    fn a_kind_articles() {
        assert_eq!(super::a_kind("uart-bus"), "a uart-bus");
        assert_eq!(super::a_kind("input"), "an input");
        assert_eq!(super::a_kind("i2c-bus"), "an i2c-bus");
        assert_eq!(super::a_kind("stepper"), "a stepper");
        assert_eq!(super::a_kind("MCU pin"), "an MCU pin");
    }

    use super::*;

    /// A name is refused with `.`, `:`, `@`, `"` or a control character in
    /// it (it becomes part of an API object id and a macro name).
    #[test]
    fn names_refuse_separators_quotes_and_control_characters() {
        let src =
            "a \"ok_name-1\"\nb \"x.y\"\nc \"q\\\"t\"\nd \"tab\\there\"\ne \"nl\\nx\"\nf \"\"\n";
        let mut ctx = Ctx::new(Path::new("t.kdl"), src);
        let doc = parse_document(&mut ctx).expect("parses");
        let got: Vec<Option<String>> = doc.nodes().iter().map(|n| name_arg(&mut ctx, n)).collect();
        assert_eq!(got[0].as_deref(), Some("ok_name-1"));
        assert!(got[1..].iter().all(Option::is_none), "{got:?}");
        assert_eq!(ctx.errors.len(), 5);
        assert!(
            ctx.errors[2].message.contains("tab\\there"),
            "{}",
            ctx.errors[2].message
        );
    }

    /// Multi-line and raw multi-line strings (macro bodies): parsed by the
    /// kdl crate with the common indentation removed, one line per source
    /// line; braces and quotes inside them do not count as nesting.
    #[test]
    fn multi_line_strings() {
        let src = "m {\n    gcode \"\"\"\n        G1 X{a + 1}\n          ECHO \\\"q\\\"\n        \"\"\"\n    raw #\"\"\"\n        ECHO \"{x}\" ; {{{\n        \"\"\"#\n}\n";
        let mut ctx = Ctx::new(Path::new("t.kdl"), src);
        let doc = parse_document(&mut ctx).expect("parses");
        let m = &doc.nodes()[0];
        let g = children(m)[0].entries()[0]
            .value()
            .as_string()
            .unwrap()
            .to_string();
        assert_eq!(g, "G1 X{a + 1}\n  ECHO \"q\"");
        let r = children(m)[1].entries()[0]
            .value()
            .as_string()
            .unwrap()
            .to_string();
        assert_eq!(r, "ECHO \"{x}\" ; {{{");
        // The string's entry span starts on the line of the opening quotes.
        let off = children(m)[0].entries()[0].span().offset();
        assert_eq!(line_col(src, off).0, 2);
        assert_eq!(too_deep(src), None);
        let deep = format!(
            "a {}{}\nb \"\"\"\n{}\n\"\"\"",
            "{ x ".repeat(3),
            "}".repeat(3),
            "{".repeat(40)
        );
        assert_eq!(too_deep(&deep), None);
    }

    #[test]
    fn suggestions() {
        let c = ["rotation-distance", "microsteps", "run-current", "endstop"];
        assert_eq!(suggest("rotation_distance", c), Some("rotation-distance"));
        assert_eq!(suggest("microstep", c), Some("microsteps"));
        assert_eq!(suggest("run-curent", c), Some("run-current"));
        assert_eq!(suggest("endsotp", c), Some("endstop"));
        assert_eq!(suggest("heater", c), None);
        assert_eq!(edit_distance("abc", "acb"), 1);
    }

    #[test]
    fn line_and_column() {
        assert_eq!(line_col("ab\ncd", 4), (2, 2));
        assert_eq!(line_col("é\nx", 3), (2, 1));
    }

    #[test]
    fn namespace_clashes() {
        let a = Origin {
            file: "a.kdl".into(),
            line: 3,
            column: 1,
        };
        let b = Origin {
            file: "b.kdl".into(),
            line: 7,
            column: 1,
        };
        let nodes = [
            NamedNode {
                ty: "stepper",
                name: "x",
                origin: &a,
            },
            NamedNode {
                ty: "axis",
                name: "x",
                origin: &b,
            },
            NamedNode {
                ty: "fan",
                name: "PA9",
                origin: &b,
            },
            NamedNode {
                ty: "fan",
                name: "part",
                origin: &b,
            },
        ];
        let d = check_namespace(&nodes, "board", |n| {
            (n == "PA9").then(|| "an MCU pin name".to_string())
        });
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].location, Some((7, 1)));
        assert!(
            d[0].message.contains("stepper \"x\" at a.kdl:3:1"),
            "{}",
            d[0].message
        );
        assert!(d[0].message.contains("axis \"x\" here"));
        assert!(d[1].message.contains("MCU pin name"));
    }
}
