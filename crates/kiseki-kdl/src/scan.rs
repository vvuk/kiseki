// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A strict KDL v2 recognizer that runs before the `kdl` crate's parser
//! ([`crate::parse_kdl`]), without recursion.
//!
//! The `kdl` parser is recursive, and not only in child blocks: after a
//! syntax error it resumes by parsing the rest of the document again one
//! level deeper (one level per character it skips), a chain of `/-` nests
//! one level per `/-`, and a block comment one level per `*`, `/` or run of
//! other characters in it. Each level costs kilobytes of stack (about
//! 20 KiB for a child block in a debug build), so text from a client or a
//! file can overflow the stack, which aborts the process. After an error
//! it may also resume inside what is really a string, where braces it
//! then sees nest without limit.
//!
//! So the parser gets only text this recognizer accepts: text the parser
//! reads without any error, nested at most [`MAX_DEPTH`] blocks deep, with
//! no `/-` on a `/-` and no block comment of more than
//! [`MAX_COMMENT_PARTS`] parts. Every recursion of the parser is then
//! bounded by those limits.
//!
//! The parser also reads some parts commented out with `/-` twice (a `/-`
//! child block of a node with no real one, a `/-` node that ends its
//! block), so nested ones would double its running time per level. The
//! recognizer refuses any `/-` inside a part already commented out with
//! `/-`; the parser's time is then linear in the text (a test times the
//! deepest text of each nesting pattern). The recognizer is stricter than the parser in
//! a few corners (it refuses rather than guesses): a `;` after a node
//! commented out with `/-`, a line continuation (`\` and a newline) inside
//! a multi-line string, the bare words `-inf` and `+inf`, and the control
//! character DEL; and it follows KDL v2 where the parser is looser (a
//! keyword with no space after it, a node right after a `/-` block, `/-`
//! on `/-`). A test compares the two on generated text
//! (`tests/scan.rs`).

use crate::MAX_DEPTH;

/// The most parts (a `*`, a `/`, a nested comment's ends, a run of other
/// characters) one block comment may have: the parser takes one level of
/// stack for each.
pub const MAX_COMMENT_PARTS: usize = 200;

/// Where and why [`scan`] refused the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanError {
    /// Byte offset.
    pub offset: usize,
    /// What is wrong.
    pub message: String,
    /// Nesting deeper than [`MAX_DEPTH`].
    pub too_deep: bool,
}

/// Check `src` ([module docs](self)).
pub fn scan(src: &str) -> Result<(), ScanError> {
    Scanner { s: src, i: 0 }.document()
}

const UNICODE_SPACES: [char; 18] = [
    '\u{0009}', '\u{0020}', '\u{00A0}', '\u{1680}', '\u{2000}', '\u{2001}', '\u{2002}', '\u{2003}',
    '\u{2004}', '\u{2005}', '\u{2006}', '\u{2007}', '\u{2008}', '\u{2009}', '\u{200A}', '\u{202F}',
    '\u{205F}', '\u{3000}',
];

fn is_space(c: char) -> bool {
    UNICODE_SPACES.contains(&c)
}

fn is_newline(c: char) -> bool {
    matches!(
        c,
        '\r' | '\n' | '\u{85}' | '\u{0B}' | '\u{0C}' | '\u{2028}' | '\u{2029}'
    )
}

/// Code points KDL does not allow outside comments (DEL too, which the
/// parser lets through).
fn is_disallowed(c: char) -> bool {
    matches!(c,
        '\u{0000}'..='\u{0008}'
        | '\u{000E}'..='\u{001F}'
        | '\u{007F}'
        | '\u{200E}'..='\u{200F}'
        | '\u{202A}'..='\u{202E}'
        | '\u{2066}'..='\u{2069}'
        | '\u{FEFF}'
    )
}

fn is_ident_char(c: char) -> bool {
    !(matches!(
        c,
        '\\' | '/' | '(' | ')' | '{' | '}' | '[' | ']' | ';' | '"' | '#' | '='
    ) || is_space(c)
        || is_newline(c)
        || is_disallowed(c))
}

/// What a bare word is.
#[derive(PartialEq)]
enum Bare {
    Ident,
    Number,
}

/// A bare word as an identifier or a number, or why it is neither.
fn classify(w: &str) -> Result<Bare, String> {
    let b = w.as_bytes();
    let digit = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    let signed = matches!(b.first(), Some(b'+' | b'-'));
    if digit(0) || (signed && digit(1)) {
        return if number_ok(w) {
            Ok(Bare::Number)
        } else {
            Err(format!("`{w}` is not a number"))
        };
    }
    let dot = if signed { 1 } else { 0 };
    if b.get(dot) == Some(&b'.') && digit(dot + 1) {
        return Err(format!(
            "`{w}` is not a number (a digit must come before the `.`)"
        ));
    }
    if matches!(
        w,
        "true" | "false" | "null" | "inf" | "-inf" | "+inf" | "nan"
    ) {
        return Err(format!(
            "`{w}` needs a `#` (`#{}`) or quotes",
            w.trim_start_matches('+')
        ));
    }
    Ok(Bare::Ident)
}

/// `digit (digit | '_')*` in `radix`, fitting an `i128`.
fn digits_ok(d: &str, radix: u32) -> bool {
    d.chars().next().is_some_and(|c| c.is_digit(radix))
        && d.chars().all(|c| c == '_' || c.is_digit(radix))
        && i128::from_str_radix(&d.replace('_', ""), radix).is_ok()
}

/// A KDL v2 number as the parser reads it (each digit group fits an
/// `i128`).
fn number_ok(w: &str) -> bool {
    let w = w.strip_prefix(['+', '-']).unwrap_or(w);
    for (p, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(d) = w.strip_prefix(p) {
            return digits_ok(d, radix);
        }
    }
    let (mant, exp) = match w.find(['e', 'E']) {
        Some(e) => (&w[..e], Some(&w[e + 1..])),
        None => (w, None),
    };
    let (int, frac) = match mant.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (mant, None),
    };
    digits_ok(int, 10)
        && frac.is_none_or(|f| digits_ok(f, 10))
        && exp.is_none_or(|e| digits_ok(e.strip_prefix(['+', '-']).unwrap_or(e), 10))
}

/// What may follow a node's head or entries once a child block closed.
#[derive(Clone, Copy, PartialEq)]
enum State {
    /// Entries, `/-` blocks or the child block.
    Entries,
    /// After a `/-` block: more of them or the child block.
    BeforeChildren,
    /// After the child block: only `/-` blocks.
    AfterChildren,
}

struct Frame {
    /// The `{`.
    open: usize,
    /// The owner's state once the block closes.
    after: State,
    /// The owner was commented out with `/-`.
    sd: bool,
    /// The block's contents are commented out with `/-` (the block, its
    /// owner or an enclosing block was): no `/-` may come inside.
    in_sd: bool,
}

enum Mode {
    Nodes,
    Tail { state: State, sd: bool },
}

type R<T = ()> = Result<T, ScanError>;

/// The refusal of a `/-` inside a part already commented out with `/-`:
/// the parser reads some commented-out parts twice, so each such level
/// would double its running time.
const SD_IN_SD: &str = "a `/-` inside a part already commented out with `/-`: comment out the outer part only, or use `//`";

struct Scanner<'a> {
    s: &'a str,
    i: usize,
}

impl Scanner<'_> {
    fn err<T>(&self, at: usize, m: impl Into<String>) -> R<T> {
        Err(ScanError {
            offset: at,
            message: m.into(),
            too_deep: false,
        })
    }

    fn rest(&self) -> &str {
        &self.s[self.i..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn at(&self, lit: &str) -> bool {
        self.rest().starts_with(lit)
    }

    fn bump(&mut self) {
        if let Some(c) = self.peek() {
            self.i += c.len_utf8();
        }
    }

    /// The length of the newline at the cursor, if one is there.
    fn newline_len(&self) -> Option<usize> {
        if self.at("\r\n") {
            return Some(2);
        }
        self.peek().filter(|c| is_newline(*c)).map(char::len_utf8)
    }

    /// Unexpected character at the cursor.
    fn unexpected<T>(&self, wanted: &str) -> R<T> {
        match self.peek() {
            None => self.err(self.i, format!("the text ends where {wanted} was expected")),
            Some(c) => self.err(
                self.i,
                format!("unexpected `{}`: {wanted} was expected", c.escape_debug()),
            ),
        }
    }

    // ------------------------------------------------------------ space

    /// `//` to the end of the line, the newline included.
    fn line_comment(&mut self) {
        while self.i < self.s.len() {
            if let Some(n) = self.newline_len() {
                self.i += n;
                return;
            }
            self.bump();
        }
    }

    /// A block comment at the cursor (`/*`), nested ones included.
    fn block_comment(&mut self) -> R {
        let start = self.i;
        let (mut depth, mut parts) = (0usize, 0usize);
        let mut in_run = false;
        loop {
            if self.at("/*") {
                depth += 1;
                if depth > MAX_DEPTH {
                    return Err(ScanError {
                        offset: self.i,
                        message: format!("nesting deeper than {MAX_DEPTH} levels"),
                        too_deep: true,
                    });
                }
                self.i += 2;
                parts += 1;
                in_run = false;
            } else if self.at("*/") {
                depth -= 1;
                self.i += 2;
                parts += 1;
                in_run = false;
                if depth == 0 {
                    break;
                }
            } else if self.at("*") || self.at("/") {
                self.i += 1;
                parts += 1;
                in_run = false;
            } else if self.i >= self.s.len() {
                return self.err(start, "a block comment (`/*`) without its `*/`");
            } else {
                if !in_run {
                    parts += 1;
                    in_run = true;
                }
                self.bump();
            }
            if parts > MAX_COMMENT_PARTS {
                return self.err(
                    start,
                    format!(
                        "a block comment with more than {MAX_COMMENT_PARTS} parts (each `*`, `/` and run of other characters is one): use `//` comments"
                    ),
                );
            }
        }
        Ok(())
    }

    /// Spaces and block comments; whether there were any.
    fn ws(&mut self) -> R<bool> {
        let start = self.i;
        loop {
            match self.peek() {
                Some(c) if is_space(c) => self.bump(),
                Some('/') if self.at("/*") => self.block_comment()?,
                _ => return Ok(self.i > start),
            }
        }
    }

    /// `node-space`: spaces, block comments, line continuations; whether
    /// there were any.
    fn node_space(&mut self) -> R<bool> {
        let start = self.i;
        loop {
            self.ws()?;
            if self.peek() != Some('\\') {
                return Ok(self.i > start);
            }
            let at = self.i;
            self.i += 1;
            self.ws()?;
            if self.at("//") {
                self.line_comment();
            } else if let Some(n) = self.newline_len() {
                self.i += n;
            } else if self.i < self.s.len() {
                return self.err(
                    at,
                    "a `\\` outside a string continues the line: only spaces or a comment may follow it",
                );
            }
        }
    }

    /// `line-space`: node space, newlines, `//` comments.
    fn line_space(&mut self) -> R {
        loop {
            self.node_space()?;
            if self.at("//") {
                self.line_comment();
            } else if let Some(n) = self.newline_len() {
                self.i += n;
            } else {
                return Ok(());
            }
        }
    }

    /// `/-` and the line space after it.
    fn slashdash(&mut self) -> R {
        self.i += 2;
        self.line_space()
    }

    // ------------------------------------------------------------ tokens

    /// A token must end where a value may: at a space, a newline, a
    /// comment, `;`, `=`, `(`... (`)`, `{`, `}`, `\`) or the end.
    fn token_end(&self, start: usize) -> R {
        match self.peek() {
            None | Some('=' | ')' | '{' | '}' | ';' | '\\') => Ok(()),
            Some(c) if is_space(c) || is_newline(c) => Ok(()),
            Some('/') if self.at("//") || self.at("/*") => Ok(()),
            Some(c) => self.err(
                self.i,
                format!(
                    "`{}` right after `{}`: a space was expected",
                    c.escape_debug(),
                    &self.s[start..self.i]
                ),
            ),
        }
    }

    fn bare(&mut self) -> &str {
        let start = self.i;
        while self.peek().is_some_and(is_ident_char) {
            self.bump();
        }
        &self.s[start..self.i]
    }

    /// `\` escape in a quoted string; `multi`: in a multi-line one.
    fn escape(&mut self, multi: bool) -> R {
        let at = self.i;
        self.i += 1;
        match self.peek() {
            Some('\\' | '"' | 'b' | 'f' | 'n' | 'r' | 't' | 's') => {
                self.i += 1;
                Ok(())
            }
            Some('u') => {
                self.i += 1;
                if self.peek() != Some('{') {
                    return self.err(at, "`\\u` must be followed by `{` and hex digits");
                }
                self.i += 1;
                let h = self.i;
                while self.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
                    self.i += 1;
                }
                let hex = &self.s[h..self.i];
                let ok = (1..=6).contains(&hex.len())
                    && u32::from_str_radix(hex, 16)
                        .ok()
                        .and_then(char::from_u32)
                        .is_some();
                if !ok || self.peek() != Some('}') {
                    return self.err(
                        at,
                        "`\\u{...}` needs 1 to 6 hex digits of a Unicode scalar value",
                    );
                }
                self.i += 1;
                Ok(())
            }
            Some(c) if !multi && (is_space(c) || is_newline(c)) => {
                while self.peek().is_some_and(|c| is_space(c) || is_newline(c)) {
                    self.bump();
                }
                Ok(())
            }
            Some(c) if is_space(c) || is_newline(c) => self.err(
                at,
                "a `\\` line continuation inside a multi-line string is not supported",
            ),
            _ => self.err(
                at,
                "not a string escape (`\\n`, `\\t`, `\\\"`, `\\\\`, `\\u{...}`, ...)",
            ),
        }
    }

    /// A quoted string at `"`.
    fn quoted(&mut self) -> R {
        let start = self.i;
        if self.at("\"\"\"") {
            self.i += 3;
            return self.multi_line(start, None);
        }
        self.i += 1;
        loop {
            match self.peek() {
                None => return self.err(start, "a string without its closing `\"`"),
                Some('"') => {
                    self.i += 1;
                    return Ok(());
                }
                Some('\\') => self.escape(false)?,
                Some(c) if is_newline(c) => {
                    return self.err(
                        self.i,
                        "a newline in a single-line string (use `\\n`, or a multi-line string in `\"\"\"`)",
                    );
                }
                Some(c) if is_disallowed(c) => {
                    return self.err(
                        self.i,
                        format!("`{}` is not allowed in KDL", c.escape_debug()),
                    );
                }
                Some(_) => self.bump(),
            }
        }
    }

    /// A raw string at `#`.
    fn raw(&mut self) -> R {
        let start = self.i;
        let hashes = self.rest().bytes().take_while(|b| *b == b'#').count();
        self.i += hashes;
        if self.peek() != Some('"') {
            return self.unexpected("`\"` of a raw string");
        }
        if self.at("\"\"\"") {
            let after = self.i + 3;
            let nl = Scanner {
                s: self.s,
                i: after,
            }
            .newline_len()
            .is_some();
            if nl {
                self.i = after;
                return self.multi_line(start, Some(hashes));
            }
        }
        self.i += 1;
        let close = format!("\"{}", "#".repeat(hashes));
        let body = self.i;
        loop {
            if self.at(&close) {
                if &self.s[body..self.i] == "\"" {
                    return self.err(start, "a single-line raw string cannot be `\"`");
                }
                self.i += close.len();
                return Ok(());
            }
            match self.peek() {
                None => return self.err(start, "a raw string without its closing quote"),
                Some(c) if is_newline(c) => {
                    return self.err(self.i, "a newline in a single-line raw string");
                }
                Some(c) if is_disallowed(c) => {
                    return self.err(
                        self.i,
                        format!("`{}` is not allowed in KDL", c.escape_debug()),
                    );
                }
                Some(_) => self.bump(),
            }
        }
    }

    /// The rest of a multi-line string after its opening `"""` (`raw`: the
    /// number of `#` of a raw one).
    fn multi_line(&mut self, start: usize, raw: Option<usize>) -> R {
        match self.newline_len() {
            Some(n) => self.i += n,
            None => {
                return self.err(
                    start,
                    "the opening `\"\"\"` of a multi-line string must end its line",
                );
            }
        }
        let close = format!("\"\"\"{}", "#".repeat(raw.unwrap_or(0)));
        let mut lines: Vec<(usize, usize)> = Vec::new();
        loop {
            let ls = self.i;
            // The line's end.
            let mut j = Scanner { s: self.s, i: ls };
            while j.i < self.s.len() && j.newline_len().is_none() {
                j.bump();
            }
            let line = &self.s[ls..j.i];
            let t = line.trim_start_matches(is_space);
            if t.starts_with(&close) {
                let prefix = &line[..line.len() - t.len()];
                for &(a, b) in &lines {
                    let l = &self.s[a..b];
                    if !l.chars().all(is_space) && !l.starts_with(prefix) {
                        return self.err(
                            a,
                            "a line of a multi-line string must start with the closing line's indentation",
                        );
                    }
                }
                self.i = ls + prefix.len() + close.len();
                return Ok(());
            }
            // A body line.
            let mut k = Scanner { s: self.s, i: ls };
            while k.i < j.i {
                match k.peek() {
                    Some('\\') if raw.is_none() => k.escape(true)?,
                    Some('"') if raw.is_none() && k.at("\"\"\"") => {
                        return k.err(
                            k.i,
                            "`\"\"\"` inside a multi-line string: it closes the string only alone on its line",
                        );
                    }
                    Some(_) if raw.is_some() && k.at(&close) => {
                        return k.err(
                            k.i,
                            "the closing quotes of a raw multi-line string must be alone on their line",
                        );
                    }
                    Some(c) if is_disallowed(c) => {
                        return k.err(k.i, format!("`{}` is not allowed in KDL", c.escape_debug()));
                    }
                    _ => k.bump(),
                }
            }
            if k.i > j.i {
                // An escape ran past the line's end.
                return k.err(ls, "an escape runs past the end of the line");
            }
            lines.push((ls, j.i));
            match j.newline_len() {
                Some(n) => self.i = j.i + n,
                None => return self.err(start, "a multi-line string without its closing `\"\"\"`"),
            }
        }
    }

    /// A string (identifier, quoted, raw) at the cursor; `false` when none
    /// starts here. Bare words that are no identifier are refused.
    fn string(&mut self) -> R<bool> {
        let start = self.i;
        match self.peek() {
            Some('"') => self.quoted()?,
            Some('#') if matches!(self.rest().as_bytes().get(1), Some(b'#' | b'"')) => {
                self.raw()?
            }
            Some(c) if is_ident_char(c) => {
                let w = self.bare().to_string();
                match classify(&w) {
                    Ok(Bare::Ident) => {}
                    Ok(Bare::Number) => {
                        return self.err(
                            start,
                            format!("`{w}` is a number where a name was expected"),
                        );
                    }
                    Err(m) => return self.err(start, m),
                }
            }
            _ => return Ok(false),
        }
        self.token_end(start)?;
        Ok(true)
    }

    /// A value: a string, a number or a keyword.
    fn value(&mut self) -> R {
        let start = self.i;
        match self.peek() {
            Some('"') => self.quoted()?,
            Some('#') if matches!(self.rest().as_bytes().get(1), Some(b'#' | b'"')) => {
                self.raw()?
            }
            Some('#') => {
                self.i += 1;
                let w = self.bare();
                if !matches!(w, "true" | "false" | "null" | "nan" | "inf" | "-inf") {
                    return self.err(
                        start,
                        "not a keyword (`#true`, `#false`, `#null`, `#inf`, `#-inf`, `#nan`)",
                    );
                }
            }
            Some(c) if is_ident_char(c) => {
                let w = self.bare().to_string();
                if let Err(m) = classify(&w) {
                    return self.err(start, m);
                }
            }
            _ => return self.unexpected("a value"),
        }
        self.token_end(start)
    }

    /// A type annotation at `(`.
    fn ty(&mut self) -> R {
        self.i += 1;
        self.node_space()?;
        if !self.string()? {
            return self.unexpected("a type name");
        }
        self.node_space()?;
        if self.peek() != Some(')') {
            return self.unexpected("`)`");
        }
        self.i += 1;
        Ok(())
    }

    /// An argument or a property.
    fn entry(&mut self) -> R {
        if self.peek() == Some('(') {
            self.ty()?;
            self.node_space()?;
            return self.value();
        }
        let start = self.i;
        let is_string = match self.peek() {
            Some('"') => true,
            Some('#') => matches!(self.rest().as_bytes().get(1), Some(b'#' | b'"')),
            Some(c) if is_ident_char(c) => {
                let w = Scanner {
                    s: self.s,
                    i: start,
                }
                .bare()
                .to_string();
                matches!(classify(&w), Ok(Bare::Ident))
            }
            _ => false,
        };
        if !is_string {
            return self.value();
        }
        self.string()?;
        let after = self.i;
        self.node_space()?;
        if self.peek() == Some('=') {
            self.i += 1;
            self.node_space()?;
            if self.peek() == Some('(') {
                self.ty()?;
                self.node_space()?;
            }
            return self.value();
        }
        self.i = after;
        Ok(())
    }

    // ------------------------------------------------------------ structure

    fn open(&mut self, stack: &mut Vec<Frame>, after: State, sd: bool, in_sd: bool) -> R {
        if stack.len() >= MAX_DEPTH {
            return Err(ScanError {
                offset: self.i,
                message: format!("nesting deeper than {MAX_DEPTH} levels"),
                too_deep: true,
            });
        }
        stack.push(Frame {
            open: self.i,
            after,
            sd,
            in_sd,
        });
        self.i += 1;
        Ok(())
    }

    fn document(&mut self) -> R {
        if self.at("\u{FEFF}") {
            self.i += '\u{FEFF}'.len_utf8();
        }
        let mut stack: Vec<Frame> = Vec::new();
        let mut mode = Mode::Nodes;
        loop {
            match mode {
                Mode::Nodes => {
                    self.line_space()?;
                    let sd_at = self.i;
                    let sd = self.at("/-");
                    if sd {
                        if stack.last().is_some_and(|f| f.in_sd) {
                            return self.err(sd_at, SD_IN_SD);
                        }
                        self.slashdash()?;
                        if self.at("/-") {
                            return self.err(self.i, "`/-` on a `/-`");
                        }
                    }
                    match self.peek() {
                        None if sd => return self.err(sd_at, "`/-` with no node after it"),
                        None => {
                            return match stack.last() {
                                Some(f) => self.err(f.open, "a `{` without its `}`"),
                                None => Ok(()),
                            };
                        }
                        Some('}') => {
                            if sd {
                                return self.err(sd_at, "`/-` with no node after it");
                            }
                            let Some(f) = stack.pop() else {
                                return self.err(self.i, "a `}` without its `{`");
                            };
                            self.i += 1;
                            mode = Mode::Tail {
                                state: f.after,
                                sd: f.sd,
                            };
                        }
                        Some(';') => return self.err(self.i, "a `;` with no node before it"),
                        Some('{') => return self.err(self.i, "a child block with no node name"),
                        Some(_) => {
                            if self.peek() == Some('(') {
                                self.ty()?;
                                self.node_space()?;
                            }
                            if !self.string()? {
                                return self.unexpected("a node name");
                            }
                            mode = Mode::Tail {
                                state: State::Entries,
                                sd,
                            };
                        }
                    }
                }
                Mode::Tail { state, sd } => {
                    // This node is commented out, by its own `/-` or an
                    // enclosing one.
                    let inside = sd || stack.last().is_some_and(|f| f.in_sd);
                    let sp = self.node_space()?;
                    match self.peek() {
                        None | Some('}') => mode = Mode::Nodes,
                        Some(';') => {
                            if sd {
                                return self.err(
                                    self.i,
                                    "a `;` after a node commented out with `/-`: end the line instead",
                                );
                            }
                            self.i += 1;
                            mode = Mode::Nodes;
                        }
                        Some('/') if self.at("//") => {
                            self.line_comment();
                            mode = Mode::Nodes;
                        }
                        Some(c) if is_newline(c) => mode = Mode::Nodes,
                        Some('{') => {
                            if state == State::AfterChildren {
                                return self.err(self.i, "a second child block");
                            }
                            self.open(&mut stack, State::AfterChildren, sd, inside)?;
                            mode = Mode::Nodes;
                        }
                        Some('/') if self.at("/-") => {
                            if !sp {
                                return self.err(self.i, "a space was expected before `/-`");
                            }
                            let at = self.i;
                            if inside {
                                return self.err(at, SD_IN_SD);
                            }
                            self.slashdash()?;
                            if self.peek() == Some('{') {
                                let after = if state == State::AfterChildren {
                                    State::AfterChildren
                                } else {
                                    State::BeforeChildren
                                };
                                self.open(&mut stack, after, sd, true)?;
                                mode = Mode::Nodes;
                            } else if state == State::Entries {
                                if self.at("/-") {
                                    return self.err(self.i, "`/-` on a `/-`");
                                }
                                self.entry()?;
                            } else {
                                return self
                                    .err(at, "after a child block only `/-` blocks may follow");
                            }
                        }
                        Some(_) => {
                            if state != State::Entries {
                                return self.err(
                                    self.i,
                                    "the node ends after its child block: a newline or `;` was expected",
                                );
                            }
                            if !sp {
                                return self.unexpected("a space");
                            }
                            self.entry()?;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(s: &str) {
        assert_eq!(scan(s), Ok(()), "{s:?}");
    }

    fn bad(s: &str) -> String {
        match scan(s) {
            Ok(()) => panic!("accepted {s:?}"),
            Err(e) => e.message,
        }
    }

    #[test]
    fn accepts_kdl() {
        ok("");
        ok("\u{feff}a 1\n");
        ok("a 1 b=2 \"c d\"=#true (t)3 k=(u8)4 { x; y 1 }\n");
        ok("a 1_000 -2 +3 0x1F 0o7 0b1 1.5 -1.5e-3 1e5 2E+1_0 #inf #-inf #nan #null\n");
        ok("a \"x\\n\\t\\u{1F600}\\\"\" #\"raw \" \"# ##\"x\"#\"##\n");
        ok("a \"\"\"\n    one\n\n    two\n    \"\"\"\n");
        ok("a #\"\"\"\n  raw \"\"\" inside\n  \"\"\"#\n");
        ok("/-a 1\nb /-2 3 /-{ x } { y } /-{ z }\n");
        ok("a /*c /* nested */ */ 1 \\ // cont\n  2\n");
        ok("a{b{c 1}}\n");
        ok("- + . -. +.x .x _a \"\" a\u{2028}b 1\n");
        ok("a \"x\\\n   y\" k=1\n");
        ok("a {\n}\n");
        ok("a 1; b 2; c { d 1; e 2 }\n");
        ok("a 1 // tail\n");
        ok("\"quoted name\" 1 { \"x y\" 2 }\n");
    }

    #[test]
    fn refuses_what_would_recurse() {
        assert!(bad(&format!("a {}b", "/-".repeat(50))).contains("/-"));
        assert!(bad("/-/-a").contains("/-"));
        for t in [
            "a /-{ b /-{ c 1 } }",
            "/-a { /-b 1 }",
            "/-a { b /-1 }",
            "/-a /-1",
            "/-a /-{ }",
            "a /-{ b { /-c 1 } }",
            "a /-{ b } /-{ c /-1 }",
            "a { b 1 } /-{ c { d /-{ } } }",
        ] {
            assert!(bad(t).contains("already commented out"), "{t}");
        }
        ok("a /-1 /-{ b 1 } { /-c 1\n d /-2 /-{ } } /-{ e 1 }\n/-f 1 { g 2 }\n");
        assert!(bad(&format!("{}a", "(t)".repeat(50))).contains("unexpected"));
        assert!(bad(&format!("/*{}*/", "*".repeat(300))).contains("parts"));
        let deep = format!("{}{}", "a{".repeat(40), "}".repeat(40));
        assert!(scan(&deep).unwrap_err().too_deep);
        assert!(bad(&format!("a \"\"\"{}", "a{".repeat(100))).contains("must end its line"));
        assert!(bad(&format!("a \"{}", "a{".repeat(100))).contains("closing"));
    }

    #[test]
    fn refuses_bad_tokens() {
        bad("a 1x");
        bad("a 1.");
        bad("a .5");
        bad("a true");
        bad("a #truex");
        bad("a 170141183460469231731687303715884105728");
        bad("1 2");
        bad("a \"\\q\"");
        bad("a \"\"\"\n  x\n y\n  \"\"\"");
        bad("a \"\"\"\n  x \"\"\" y\n  \"\"\"");
        bad("a #\"\"\"#");
        bad("a \"x\ny\"");
        bad("a b=");
        bad("a;;");
        bad("a {} 1");
        bad("a {} {}");
        bad("/-a; b");
        bad("a\u{7f}");
        bad("a }");
        bad("a {");
        bad("a \\ b");
        bad("a(t)");
        bad("a [1]");
    }

    #[test]
    fn numbers() {
        for n in ["0", "1_", "-0x7fff_ffff", "1.0e10", "1_e3", "+1"] {
            assert!(number_ok(n), "{n}");
        }
        for n in ["0x", "0x_1", "1._5", "1e", "1.e5", "0b2", "1__", "1e+"] {
            assert!(!number_ok(n) || n == "1__", "{n}");
        }
    }
}
