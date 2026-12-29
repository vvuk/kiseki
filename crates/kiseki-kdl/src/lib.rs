// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Shared KDL v2 machinery for Kiseki's strict files: board definitions
//! (`kiseki-board`) and printer configs (`kiseki-config`).
//!
//! Both formats have the same rules: a closed vocabulary (unknown nodes and
//! properties are errors, with a "did you mean" hint), every problem
//! reported with file, line and column, and one layering rule for files
//! (`include`, `based-on`): the KDL trees are **merged** before the typed
//! parse, with `remove <type> [<name>]` at any depth (module `merge`, user
//! decisions 2026-12-14). See `docs/config.md`, "Includes", and
//! `docs/board-definition.md`, "Basing one board on another".
//!
//! * [`Diagnostic`], [`Error`]: problems with location and help.
//! * [`SourceMap`]: the files of a layered document in one offset space.
//! * [`Ctx`]: collects errors and warnings for one file or a source map.
//! * [`Spots`]: where each value of a merged node was written, for checks
//!   made after the parse.
//! * [`parse_kdl`], [`parse_document`]: the one guarded way to parse KDL
//!   text ([`scan`] first, then the `kdl` crate's KDL v2 parser).
//! * shape and value helpers ([`shape`], [`arg`], [`req`], [`v_str`], ...).
//! * [`suggest`]: closest candidate for a misspelt word.
//! * [`MergeRules`], [`merge_layer`]: the merge/remove layering.
//! * [`effective::render`]: a merged tree printed back as KDL with the
//!   file and line of each value.
//! * [`edit`]: the outline of KDL text and lossless edits on it.
//! * [`Overrides`]: draft texts a loader reads in place of files.
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use kdl::{KdlDocument, KdlEntry, KdlNode, KdlValue};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use kdl;

pub mod edit;
pub mod effective;
mod merge;
mod overrides;
pub mod recorder;
pub mod scan;
pub mod schema;
pub use merge::{ChildKind, DEPENDS_ON, MergeRules, merge_layer};
pub use overrides::{Limits, Overrides, normalize as normalize_path};

// ------------------------------------------------------------------ errors

/// One problem in a file.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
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

impl Diagnostic {
    /// The diagnostic as a [`kiseki_term::Message`] of `level`
    /// ([`kiseki_term::Level::Warning`] or [`kiseki_term::Level::Error`]):
    /// the location bold, the level word in its colour, the message, and
    /// the help indented under it (`docs/development.md`, "CLI messages").
    pub fn message(&self, level: kiseki_term::Level) -> kiseki_term::Message {
        let mut at = self.file.display().to_string();
        if let Some((l, c)) = self.location {
            at.push_str(&format!(":{l}:{c}"));
        }
        let m = kiseki_term::Message::new(level, self.message.clone()).at(at);
        match &self.help {
            Some(h) => m.help(h.clone()),
            None => m,
        }
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message(kiseki_term::Level::Error))
    }
}

/// All problems found while loading a file (and the files it includes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(pub Vec<Diagnostic>);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A blank line between diagnostics (the program prints them one
        // per line; logs and the API keep the separation).
        f.write_str(
            &self
                .0
                .iter()
                .map(ToString::to_string)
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

/// Where each value of a node was written. After layering, the values of
/// one node can come from several files (module `merge`), and the node's
/// own origin is where it was first defined. A check made after the parse
/// reports at the value it is about through this, so the diagnostic names
/// the file and line that wrote the value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Spots {
    node: Origin,
    /// Key, where it was written, and when: the rank of its layer (later
    /// layers higher), then its offset (later in one file higher).
    values: Vec<(String, Origin, (usize, usize))>,
}

impl Spots {
    /// The spots of `node` and of every value under it. Keys: a property
    /// is `"key="`, a child `"name"`, the values under a child
    /// `"name/key="`, `"name/child"` and so on (a repeated child: its
    /// first). A child with a string first argument is also
    /// [`Spots::keyed`], so each of a repeated child's (a `pivot` per
    /// stepper) is found. A child that a `remove` took out of the merged
    /// node, and that no later layer wrote again, is at that `remove`.
    pub fn new(ctx: &Ctx<'_>, node: &KdlNode) -> Spots {
        let mut s = Spots {
            node: ctx.origin(node.span().offset()),
            values: Vec::new(),
        };
        s.add(ctx, "", node);
        s
    }

    /// The key of the child `ty` named `name` (its first argument).
    pub fn keyed(ty: &str, name: &str) -> String {
        format!("{ty} {name:?}")
    }

    fn has(&self, key: &str) -> bool {
        self.values.iter().any(|v| v.0 == key)
    }

    fn push(&mut self, ctx: &Ctx<'_>, key: String, offset: usize) {
        if !self.has(&key) {
            self.values.push((
                key,
                ctx.origin(offset),
                (ctx.trace.rank(ctx.file_index(offset), offset), offset),
            ));
        }
    }

    fn add(&mut self, ctx: &Ctx<'_>, prefix: &str, node: &KdlNode) {
        for e in node.entries() {
            if let Some(k) = e.name() {
                self.push(ctx, format!("{prefix}{}=", k.value()), e.span().offset());
            }
        }
        for c in children(node) {
            let ty = c.name().value();
            let first = c.entries().iter().find(|e| e.name().is_none());
            if let Some(name) = first.and_then(|e| e.value().as_string()) {
                let keyed = format!("{prefix}{}", Spots::keyed(ty, name));
                self.push(ctx, keyed, c.span().offset());
            }
            let key = format!("{prefix}{ty}");
            if self.has(&key) {
                continue;
            }
            self.push(ctx, key.clone(), c.span().offset());
            self.add(ctx, &format!("{key}/"), c);
        }
        for (ty, name, off) in ctx.trace.removed_under(node.span().offset()) {
            if let Some(name) = name.and_then(|v| v.as_string()) {
                let keyed = format!("{prefix}{}", Spots::keyed(&ty, name));
                self.push(ctx, keyed, off);
            }
            self.push(ctx, format!("{prefix}{ty}"), off);
        }
    }

    /// Where `key` was written, if it was.
    pub fn get(&self, key: &str) -> Option<&Origin> {
        self.values.iter().find(|v| v.0 == key).map(|v| &v.1)
    }

    /// Where the node was defined (first).
    pub fn node(&self) -> &Origin {
        &self.node
    }

    /// Where the value a diagnostic is about was written: of `keys`, the
    /// one written last (by layer, then by position in the file; the first
    /// given for one spot); the node when none of them was written.
    pub fn at(&self, keys: &[&str]) -> &Origin {
        let mut best: Option<&(String, Origin, (usize, usize))> = None;
        for k in keys {
            if let Some(v) = self.values.iter().find(|v| v.0 == *k)
                && best.is_none_or(|b| v.2 > b.2)
            {
                best = Some(v);
            }
        }
        best.map_or(&self.node, |b| &b.1)
    }
}

/// One file of a [`SourceMap`].
#[derive(Clone, Debug)]
pub struct SourceFile {
    /// The file.
    pub file: PathBuf,
    /// Its text.
    pub src: Arc<str>,
    /// Offset of its first byte in the map's offset space.
    pub base: usize,
}

/// The files of a layered document in one offset space: each file's
/// parsed tree has its spans shifted by the file's base ([`shift_spans`]),
/// so the nodes of several files can sit in one merged tree and every span
/// still names its file, line and column. Cheap to clone.
#[derive(Clone, Debug, Default)]
pub struct SourceMap(Arc<Vec<SourceFile>>);

impl SourceMap {
    /// An empty map.
    pub fn new() -> Self {
        SourceMap::default()
    }

    /// A map of one file at base 0.
    pub fn single(file: &Path, src: &str) -> Self {
        let mut m = SourceMap::new();
        m.add(file.to_path_buf(), Arc::from(src));
        m
    }

    /// Add a file after the others; returns its base.
    pub fn add(&mut self, file: PathBuf, src: Arc<str>) -> usize {
        let files = Arc::make_mut(&mut self.0);
        // One byte of gap: an offset at the very end of a file (an error
        // "at end of input") still maps to that file.
        let base = files.last().map_or(0, |f| f.base + f.src.len() + 1);
        files.push(SourceFile { file, src, base });
        base
    }

    /// The files, in the order added.
    pub fn files(&self) -> &[SourceFile] {
        &self.0
    }

    /// The file holding `offset`, its text and the offset within it. An
    /// offset past every file maps to the last one (clamped); an empty map
    /// gives `None`.
    pub fn locate(&self, offset: usize) -> Option<(&Path, &str, usize)> {
        let i = self
            .0
            .partition_point(|f| f.base <= offset)
            .checked_sub(1)?;
        let f = &self.0[i];
        Some((&f.file, &f.src, (offset - f.base).min(f.src.len())))
    }

    /// Read `src` as one more file of the map: depth check, KDL v2 parse,
    /// spans shifted into the map's offset space. Syntax problems are
    /// returned as diagnostics (and `None`).
    pub fn parse(&mut self, file: &Path, src: &str) -> Result<KdlDocument, Vec<Diagnostic>> {
        let base = self.add(file.to_path_buf(), Arc::from(src));
        let mut ctx = Ctx::new(file, src);
        match parse_document(&mut ctx) {
            Some(mut doc) => {
                shift_spans(&mut doc, base);
                Ok(doc)
            }
            None => Err(ctx.errors),
        }
    }
}

/// Shift every span in `doc` (nodes, names, type annotations, entries,
/// child documents) by `by` bytes: the file's base in a [`SourceMap`].
pub fn shift_spans(doc: &mut KdlDocument, by: usize) {
    // `kdl`'s span type is `miette::SourceSpan`; it converts from
    // `(offset, len)`.
    macro_rules! sh {
        ($s:expr, $by:expr) => {{
            let s = $s;
            (s.offset() + $by, s.len())
        }};
    }
    doc.set_span(sh!(doc.span(), by));
    for n in doc.nodes_mut() {
        n.set_span(sh!(n.span(), by));
        let ns = sh!(n.name().span(), by);
        n.name_mut().set_span(ns);
        if let Some(t) = n.ty_mut() {
            t.set_span(sh!(t.span(), by));
        }
        for e in n.entries_mut() {
            e.set_span(sh!(e.span(), by));
            if let Some(k) = e.name_mut() {
                k.set_span(sh!(k.span(), by));
            }
            if let Some(t) = e.ty_mut() {
                t.set_span(sh!(t.span(), by));
            }
        }
        if let Some(c) = n.children_mut() {
            shift_spans(c, by);
        }
    }
}

#[derive(Debug)]
enum Sources<'s> {
    One(&'s Path, &'s str),
    Map(SourceMap),
}

/// Collects diagnostics (errors and warnings) for one file, or for a
/// layered document of several files ([`Ctx::with_map`]): every offset is
/// mapped back to its file, line and column.
#[derive(Debug)]
pub struct Ctx<'s> {
    sources: Sources<'s>,
    /// Problems found so far.
    pub errors: Vec<Diagnostic>,
    /// Problems that do not stop the file from loading.
    pub warnings: Vec<Diagnostic>,
    /// What the merge left for the typed parse (module `merge`).
    trace: merge::Trace,
}

impl<'s> Ctx<'s> {
    /// New context for `file` with text `src` (offsets from 0).
    pub fn new(file: &'s Path, src: &'s str) -> Self {
        Ctx {
            sources: Sources::One(file, src),
            errors: Vec::new(),
            warnings: Vec::new(),
            trace: merge::Trace::default(),
        }
    }

    /// New context over the files of `map` (offsets in its space).
    pub fn with_map(map: SourceMap) -> Ctx<'static> {
        Ctx {
            sources: Sources::Map(map),
            errors: Vec::new(),
            warnings: Vec::new(),
            trace: merge::Trace::default(),
        }
    }

    /// The same sources and what a merge left, with no diagnostics: for
    /// layering more on a merged tree.
    pub fn fork(&self) -> Ctx<'static> {
        Ctx {
            trace: self.trace.clone(),
            ..Ctx::with_map(self.source_map())
        }
    }

    /// The index of the file holding `offset` (0 for a one-file context).
    fn file_index(&self, offset: usize) -> usize {
        match &self.sources {
            Sources::One(..) => 0,
            Sources::Map(m) => m.0.partition_point(|f| f.base <= offset).saturating_sub(1),
        }
    }

    /// Where a diagnostic about the missing child `child` of `node` goes:
    /// the `remove` that took it out of the merged node, if one did, else
    /// the node.
    pub fn missing_at(&self, node: &KdlNode, child: &str) -> usize {
        self.trace
            .removed_from(node.span().offset(), child)
            .unwrap_or(node.span().offset())
    }

    /// The sources as a map (a one-file context gives a map of that file).
    pub fn source_map(&self) -> SourceMap {
        match &self.sources {
            Sources::One(f, s) => SourceMap::single(f, s),
            Sources::Map(m) => m.clone(),
        }
    }

    /// The first file (the one file of a one-file context).
    pub fn file(&self) -> &Path {
        match &self.sources {
            Sources::One(f, _) => f,
            Sources::Map(m) => m.files().first().map_or(Path::new(""), |f| &f.file),
        }
    }

    /// The first file's text.
    pub fn src(&self) -> &str {
        match &self.sources {
            Sources::One(_, s) => s,
            Sources::Map(m) => m.files().first().map_or("", |f| &f.src),
        }
    }

    /// The file `offset` is in, its text, and the offset within it.
    pub fn locate(&self, offset: usize) -> (&Path, &str, usize) {
        match &self.sources {
            Sources::One(f, s) => (f, s, offset.min(s.len())),
            Sources::Map(m) => m.locate(offset).unwrap_or((Path::new(""), "", 0)),
        }
    }

    /// The file `offset` is in: relative paths written at `offset` are
    /// relative to it.
    pub fn file_at(&self, offset: usize) -> &Path {
        self.locate(offset).0
    }

    fn diag(&self, offset: usize, message: String, help: Option<String>) -> Diagnostic {
        let (f, s, o) = self.locate(offset);
        // A value kept under a node whose kind a later layer changed: say
        // so, the value is likely the old kind's.
        let help = match (help, self.trace.note(offset)) {
            (h, None) => h,
            (None, Some(n)) => Some(n.to_string()),
            (Some(h), Some(n)) => Some(format!("{h}; {n}")),
        };
        Diagnostic::at(f, s, o, message, help)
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
        let d = self.diag(offset, message.into(), help.map(Into::into));
        self.errors.push(d);
    }

    /// Report a warning at `offset` with an optional hint.
    pub fn warn(
        &mut self,
        offset: usize,
        message: impl Into<String>,
        help: Option<impl Into<String>>,
    ) {
        let d = self.diag(offset, message.into(), help.map(Into::into));
        self.warnings.push(d);
    }

    /// The origin of `offset`.
    pub fn origin(&self, offset: usize) -> Origin {
        let (f, s, o) = self.locate(offset);
        Origin::new(f, s, o)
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

/// Why [`parse_kdl`] gave no document.
#[derive(Debug)]
pub enum ParseError {
    /// Nesting deeper than [`MAX_DEPTH`] at this byte offset. The text was
    /// not given to the parser.
    TooDeep(usize),
    /// Refused by [`scan::scan`] at this byte offset, with why. The text
    /// was not given to the parser.
    Refused(usize, String),
    /// The parser's syntax errors (text [`scan::scan`] accepted).
    Syntax(kdl::KdlError),
}

impl ParseError {
    /// The first problem as one line.
    pub fn message(&self) -> String {
        match self {
            ParseError::TooDeep(_) => format!("nesting deeper than {MAX_DEPTH} levels"),
            ParseError::Refused(_, m) => m.clone(),
            ParseError::Syntax(e) => e
                .diagnostics
                .first()
                .and_then(|d| d.message.clone())
                .unwrap_or_else(|| "KDL syntax error".into()),
        }
    }
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for ParseError {}

/// The one way Kiseki parses KDL text: [`scan::scan`] first, then the
/// `kdl` crate's KDL v2 parser on what it accepts. The parser is
/// recursive (child blocks, `/-`, block comments, and every resumption
/// after a syntax error), so some text would overflow the stack, which
/// aborts the process with no unwinding and no fault handling; the scan
/// refuses that text without recursion. Every parse of text from a file
/// or a client goes through here (clippy refuses the `kdl` crate's own
/// parse functions elsewhere).
///
/// A document parsed here is at most [`MAX_DEPTH`] levels deep, which
/// bounds every recursion over it (merge, outline, render).
#[allow(clippy::disallowed_methods)] // the one guarded call
pub fn parse_kdl(src: &str) -> Result<KdlDocument, ParseError> {
    if let Err(e) = scan::scan(src) {
        return Err(if e.too_deep {
            ParseError::TooDeep(e.offset)
        } else {
            ParseError::Refused(e.offset, e.message)
        });
    }
    KdlDocument::parse_v2(src).map_err(ParseError::Syntax)
}

/// Parse `ctx.src()` through [`parse_kdl`];
/// syntax errors go to `ctx` and give `None`.
pub fn parse_document(ctx: &mut Ctx<'_>) -> Option<KdlDocument> {
    match parse_kdl(ctx.src()) {
        Ok(d) => Some(d),
        Err(ParseError::TooDeep(off)) => {
            ctx.err(off, format!("nesting deeper than {MAX_DEPTH} levels"));
            None
        }
        Err(ParseError::Refused(off, m)) => {
            ctx.err(off, format!("KDL v2 syntax: {m}"));
            None
        }
        Err(ParseError::Syntax(e)) => {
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
    recorder::shape(ctx, node, max_args, props, children);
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
    recorder::unknown_child(ctx, child, allowed);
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
        ctx.missing_at(node, child),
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
/// be written (`docs/dev/09-host.md`, "The object model").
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
    recorder::enumeration(
        ctx,
        e,
        options.iter().map(|(k, _)| (*k).to_string()).collect(),
    );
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
/// after layering (a merge of the same type and name is one node). A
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
