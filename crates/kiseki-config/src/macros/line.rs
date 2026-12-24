// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The one lexer of G-code lines with macro syntax: console, file and batch
//! lines, `job.start {"run"}` and macro bodies all go through it.
//!
//! - [`head`] reads a line's start: leading space and `( ... )` comments,
//!   an optional `N<digits>` line number, the command word; [`classify`]
//!   decides what the word is (classic, control, directive, macro,
//!   extended, unknown, computed).
//! - [`atoms`] reads the rest: comments (`;` to the end, `( ... )`; at run
//!   time `*` ends the line), `{expr}` and `{{`/`}}` in a body, and on a
//!   line with `KEY=VALUE` parameters the quoted values: a `"` right after
//!   the `=` of a `KEY=` opens one, `\"` and `\\` are its only escapes.
//! - [`words`] groups the atoms into the arguments: `KEY=VALUE` (the value
//!   quoted or not) or a bare word.
//!
//! A call is then structure: [`Arg`]s with typed values, handed to a
//! macro's `bind` or an extended command's handler without being written
//! out and read again. A classic G-code line stays text: [`text_line`]
//! gives it with its comments removed, from its command word on, and
//! `kiseki-gcode` reads its letter-and-number words.

use super::braces::{self, Tok};
use super::{BUILTIN_COMMANDS, Value, number_form};

// ------------------------------------------------------------------ head

/// What follows the run of letters, digits and `_` that starts a command
/// word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// The word ends: whitespace, a comment, `*`, `)`, or the line's end.
    End,
    /// An `{expression}` (body lines only).
    Expr,
    /// Any other character (`SET_FAN_SPEED=3`, `G1.5`, `SAY"x"`).
    Other,
}

/// A line's start.
#[derive(Clone, Debug, PartialEq)]
pub struct Head {
    /// Char index of the command word (after space, comments and a line
    /// number).
    pub word_at: usize,
    /// The run of letters, digits and `_` the word starts with.
    pub lead: String,
    /// What follows it.
    pub next: Next,
    /// Char index after the word: after `lead`, or for a word with an
    /// expression after the whole word (up to whitespace or a comment).
    pub end: usize,
}

/// Char index after whitespace and `( ... )` comments from `i`.
fn skip_space(cs: &[char], mut i: usize) -> usize {
    loop {
        match cs.get(i) {
            Some(c) if c.is_whitespace() => i += 1,
            Some(')') => i += 1,
            Some('(') => {
                while cs.get(i).is_some_and(|c| *c != ')') {
                    i += 1;
                }
                i += 1;
            }
            _ => return i.min(cs.len()),
        }
    }
}

/// Char index of the command word: after leading space and comments, an
/// `N<digits>` line number, and the space and comments after it.
fn skip_line_number(cs: &[char]) -> usize {
    let mut i = skip_space(cs, 0);
    if matches!(cs.get(i), Some('N' | 'n')) && cs.get(i + 1).is_some_and(char::is_ascii_digit) {
        i += 1;
        // A stray `)` inside the number is dropped (`N97)1` is `N971`).
        while cs.get(i).is_some_and(|c| c.is_ascii_digit() || *c == ')') {
            i += 1;
        }
        i = skip_space(cs, i);
    }
    i
}

/// The start of `cs`. With `braces` (a body line) a `{` that is not `{{`
/// right after the lead is an expression, and the word runs to whitespace
/// or a comment.
pub fn head(cs: &[char], braces: bool) -> Result<Head, (usize, String)> {
    let word_at = skip_line_number(cs);
    let mut i = word_at;
    while cs
        .get(i)
        .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
    {
        i += 1;
    }
    let lead: String = cs[word_at..i].iter().collect();
    let next = match cs.get(i) {
        None => Next::End,
        Some(c) if c.is_whitespace() || matches!(c, ';' | '(' | ')' | '*') => Next::End,
        Some('{') if braces && cs.get(i + 1) != Some(&'{') => Next::Expr,
        Some(_) => Next::Other,
    };
    let mut end = i;
    if next == Next::Expr {
        while end < cs.len() && !cs[end].is_whitespace() && cs[end] != ';' && cs[end] != '(' {
            end = braces::tok(cs, end)?.1;
        }
    }
    Ok(Head {
        word_at,
        lead,
        next,
        end,
    })
}

/// What a command word is: decides the syntax of the rest of its line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Class {
    /// An ordinary G-code line (`G1`, `M117`, `G{n}`, anything not an
    /// extended word): text, never `KEY=VALUE` parameters.
    Classic,
    /// `IF`, `ELSEIF`, `ELSE`, `END`, `WHILE`, `LET` (upper case).
    Control(String),
    /// `ECHO`, `ABORT`, `PROGRESS` (upper case): free text.
    Directive(String),
    /// A macro of the config (its name).
    Macro(String),
    /// A built-in extended command (`SET_FAN_SPEED`).
    Extended(String),
    /// Any other extended-style word (`EXCLUDE_OBJECT_START`, a typo).
    Unknown(String),
    /// A body word holding an expression (`{cmd}`, `{p}_HEAT`).
    Computed,
}

impl Class {
    /// Whether the rest of the line is `KEY=VALUE` parameters with quoted
    /// values.
    pub fn quoting(&self) -> bool {
        !matches!(self, Class::Classic | Class::Directive(_))
    }
}

/// The directive words whose text is free text.
pub const DIRECTIVES: [&str; 3] = ["ECHO", "ABORT", "PROGRESS"];

/// What the config makes of a command word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Named {
    /// A macro, or a plugin's command.
    Macro,
    /// The new name of an overridden built-in command (`rename-previous=`),
    /// which it still runs, with that command's own syntax.
    Renamed(&'static str),
}

/// Classify a command word: its lead and what follows it, `names`
/// asked with the upper-case lead. A numbered word is classic also when a
/// macro overrides it ([`classic_name`]). The one place this is decided, for
/// body lines and for console, file and batch lines alike: a macro or
/// built-in extended word is one also when another character follows it
/// (`SET_FAN_SPEED=1`, `SAY"x"`: its arguments start there, and do not lex); a
/// single letter (`G 1`) or any other word glued to such a character is
/// classic.
pub fn classify(lead: &str, next: Next, names: &dyn Fn(&str) -> Option<Named>) -> Class {
    let up = lead.to_ascii_uppercase();
    let one_letter = lead.len() == 1 && lead.chars().all(|c| c.is_ascii_alphabetic());
    let control = super::CONTROL_WORDS.contains(&up.as_str());
    if control && next != Next::Other {
        return if DIRECTIVES.contains(&up.as_str()) {
            Class::Directive(up)
        } else {
            Class::Control(up)
        };
    }
    if next == Next::Expr {
        return if one_letter {
            Class::Classic
        } else {
            Class::Computed
        };
    }
    if up.is_empty() || number_form(&up) {
        return Class::Classic;
    }
    match names(&up) {
        Some(Named::Macro) => return Class::Macro(up),
        Some(Named::Renamed(b)) if number_form(b) => return Class::Classic,
        Some(Named::Renamed(_)) => return Class::Extended(up),
        None => {}
    }
    if BUILTIN_COMMANDS.contains(&up.as_str()) {
        Class::Extended(up)
    } else if next == Next::Other || one_letter {
        Class::Classic
    } else {
        Class::Unknown(up)
    }
}

// ------------------------------------------------------------------ atoms

/// One element of a line after comments are removed.
#[derive(Clone, Debug, PartialEq)]
pub enum A {
    /// A character that may be syntax (space, `=`, `*`, `"` outside
    /// quotes).
    Lit(char),
    /// A character that is only text: inside a quoted value, an escape,
    /// or a doubled brace.
    Esc(char),
    /// `{expr}`: its source.
    Expr(String),
    /// The `"` opening a quoted value.
    Open,
    /// The `"` closing it.
    Close,
}

/// An atom and the char index it starts at.
#[derive(Clone, Debug, PartialEq)]
pub struct Atom {
    /// Char index in the line.
    pub at: usize,
    /// What.
    pub a: A,
}

const UNTERMINATED: &str = "unterminated quoted value (a `\"` after `=` needs its closing `\"`)";

fn bad_escape(c: &str) -> String {
    format!("unknown escape `\\{c}` in a quoted value (only `\\\"` and `\\\\`)")
}

/// The atoms of `cs[from..]`. `braces`: a body line (`{expr}`, `{{`, `}}`;
/// `*` is a character); else a run-time line (braces are text, `*` ends
/// the line as a checksum). `quoting`: quoted values exist on this line.
/// Errors are (char index, message).
pub fn atoms(
    cs: &[char],
    from: usize,
    braces: bool,
    quoting: bool,
) -> Result<Vec<Atom>, (usize, String)> {
    let mut out = Vec::new();
    let (mut paren, mut inq) = (false, false);
    // The last atom was the first `=` of its word, and the word has one.
    let (mut after_key, mut word_eq) = (false, false);
    let mut i = from;
    let tok = |i: usize| -> Result<(Tok, usize), (usize, String)> {
        if braces {
            braces::tok(cs, i)
        } else {
            Ok((
                Tok::Lit {
                    c: cs[i],
                    escaped: false,
                },
                i + 1,
            ))
        }
    };
    while i < cs.len() {
        if paren {
            paren = cs[i] != ')';
            i += 1;
            continue;
        }
        let (t, n) = tok(i)?;
        let at = i;
        i = n;
        let a = match t {
            Tok::Expr { start, end } => A::Expr(cs[start..end].iter().collect()),
            Tok::Lit { c, escaped: true } => A::Esc(c),
            Tok::Lit { c: '\\', .. } if inq => match cs.get(n) {
                None => return Err((at, UNTERMINATED.into())),
                Some(_) => {
                    let (t2, n2) = tok(n)?;
                    match t2 {
                        Tok::Lit {
                            c: e @ ('"' | '\\'),
                            escaped: false,
                        } => {
                            i = n2;
                            A::Esc(e)
                        }
                        Tok::Lit { c, .. } => return Err((at, bad_escape(&c.to_string()))),
                        Tok::Expr { .. } => return Err((at, bad_escape("{"))),
                    }
                }
            },
            Tok::Lit { c: '"', .. } if inq => {
                inq = false;
                A::Close
            }
            Tok::Lit { c, .. } if inq => A::Esc(c),
            Tok::Lit { c: '"', .. } if quoting && after_key => {
                inq = true;
                A::Open
            }
            Tok::Lit { c: ';', .. } => break,
            Tok::Lit { c: '*', .. } if !braces => break,
            Tok::Lit { c: '(', .. } => {
                paren = true;
                continue;
            }
            Tok::Lit { c, .. } => A::Lit(c),
        };
        after_key = a == A::Lit('=') && !word_eq;
        if a == A::Lit('=') {
            word_eq = true;
        }
        if matches!(a, A::Lit(c) if c.is_whitespace()) {
            word_eq = false;
        }
        out.push(Atom { at, a });
    }
    if inq {
        return Err((cs.len(), UNTERMINATED.into()));
    }
    Ok(out)
}

/// Atoms written back as source text (for messages).
pub fn show(atoms: &[Atom]) -> String {
    let mut s = String::new();
    let mut inq = false;
    for a in atoms {
        match &a.a {
            A::Lit(c) => s.push(*c),
            A::Esc(c) if inq && matches!(c, '"' | '\\') => {
                s.push('\\');
                s.push(*c);
            }
            A::Esc(c @ ('{' | '}')) if !inq => {
                s.push(*c);
                s.push(*c);
            }
            A::Esc(c) => s.push(*c),
            A::Expr(e) => {
                s.push('{');
                s.push_str(e);
                s.push('}');
            }
            A::Open | A::Close => {
                inq = matches!(a.a, A::Open);
                s.push('"');
            }
        }
    }
    s
}

// ------------------------------------------------------------------ words

/// A piece of a value: text, or an expression (body lines).
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    /// Text.
    Text(String),
    /// `{expr}`: its source and the char index of its first character.
    Expr(String, usize),
}

/// One argument word as written.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    /// `KEY` of `KEY=VALUE`; `None` for a bare word (no `=`).
    pub key: Option<String>,
    /// The value (a bare word: the whole word).
    pub value: Vec<Piece>,
    /// The value was quoted.
    pub quoted: bool,
    /// Char index of the word.
    pub at: usize,
    /// Char index of the value.
    pub value_at: usize,
}

impl Word {
    /// The value's text when it has no expression.
    pub fn text(&self) -> Option<String> {
        let mut s = String::new();
        for p in &self.value {
            match p {
                Piece::Text(t) => s.push_str(t),
                Piece::Expr(..) => return None,
            }
        }
        Some(s)
    }
}

fn pieces(atoms: &[Atom]) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    for a in atoms {
        match &a.a {
            A::Lit(c) | A::Esc(c) => match out.last_mut() {
                Some(Piece::Text(t)) => t.push(*c),
                _ => out.push(Piece::Text(c.to_string())),
            },
            A::Expr(e) => out.push(Piece::Expr(e.clone(), a.at + 1)),
            A::Open | A::Close => {}
        }
    }
    out
}

/// A `*` outside quotes and braces in a body: it would start a checksum.
pub const STAR: &str = "`*` outside `{}` starts a G-code checksum and would be dropped; write the arithmetic inside the braces (`X{a * 2}`)";

/// Group atoms into argument words at whitespace outside quoted values.
/// `body`: a `*` outside quotes and braces is an error (else the atoms
/// have none). A stray `)` is dropped. Errors: no spaces around `=`, a
/// key that is not plain text, text after a closing quote.
pub fn words(atoms: &[Atom], body: bool) -> Result<Vec<Word>, (usize, String)> {
    let mut groups: Vec<&[Atom]> = Vec::new();
    let mut kept: Vec<Atom> = Vec::new();
    for a in atoms {
        match a.a {
            A::Lit('*') if body => return Err((a.at, STAR.into())),
            A::Lit(')') => {}
            _ => kept.push(a.clone()),
        }
    }
    let mut start = 0;
    for (i, a) in kept.iter().enumerate() {
        if matches!(a.a, A::Lit(c) if c.is_whitespace()) {
            if i > start {
                groups.push(&kept[start..i]);
            }
            start = i + 1;
        }
    }
    if kept.len() > start {
        groups.push(&kept[start..]);
    }
    let mut out = Vec::new();
    for (gi, g) in groups.iter().enumerate() {
        let prev = gi.checked_sub(1).map(|p| groups[p]);
        let after_eq = g[0].a == A::Lit('"')
            && prev.is_some_and(|p| p.last().is_some_and(|a| a.a == A::Lit('=')));
        if g[0].a == A::Lit('=') || after_eq {
            let shown = match prev {
                Some(p) => format!("{} {}", show(p), show(g)),
                None => show(g),
            };
            return Err((
                g[0].at,
                format!("`{shown}`: no spaces around `=` (write `KEY=VALUE`, `KEY=\"text\"`)"),
            ));
        }
        let at = g[0].at;
        let Some(p) = g.iter().position(|a| a.a == A::Lit('=')) else {
            out.push(Word {
                key: None,
                value: pieces(g),
                quoted: false,
                at,
                value_at: at,
            });
            continue;
        };
        let key: Option<String> = g[..p]
            .iter()
            .map(|a| match a.a {
                A::Lit(c) if c != '"' => Some(c),
                _ => None,
            })
            .collect();
        let Some(key) = key else {
            return Err((at, format!("`{}` is not KEY=VALUE", show(g))));
        };
        let v = &g[p + 1..];
        let value_at = v.first().map_or(g[p].at + 1, |a| a.at);
        let (value, quoted) = if v.first().is_some_and(|a| a.a == A::Open) {
            let close = v.iter().position(|a| a.a == A::Close).unwrap_or(v.len());
            if close + 1 < v.len() {
                return Err((
                    v[close + 1].at,
                    format!(
                        "`{}` after the closing quote of `{}` (a quoted value ends at its quote)",
                        show(&v[close + 1..]),
                        show(g)
                    ),
                ));
            }
            (pieces(&v[1..close]), true)
        } else {
            (pieces(v), false)
        };
        out.push(Word {
            key: Some(key),
            value,
            quoted,
            at,
            value_at,
        });
    }
    Ok(out)
}

// ------------------------------------------------------------------ args

/// An argument's value when the call runs.
#[derive(Clone, Debug, PartialEq)]
pub enum ArgValue {
    /// Unquoted text (`N=5`, `T=abc`): typed by the receiving parameter.
    Text(String),
    /// A quoted value: always a string.
    Quoted(String),
    /// A whole unquoted `{expression}`: its own typed value.
    Typed(Value),
    /// The number after a letter of a classic line (`X10`; empty for a
    /// bare `X`): the letter is the key.
    Word(String),
}

impl ArgValue {
    /// The value as text (a typed value as it is written into a line).
    pub fn text(&self) -> String {
        match self {
            ArgValue::Text(s) | ArgValue::Quoted(s) | ArgValue::Word(s) => s.clone(),
            ArgValue::Typed(v) => v.render(),
        }
    }
}

/// One argument of a call.
#[derive(Clone, Debug, PartialEq)]
pub struct Arg {
    /// `KEY` as written; `None` for a bare word (its text is the value).
    pub key: Option<String>,
    /// The value.
    pub value: ArgValue,
}

/// `s` as a quoted value: `"` and `\` escaped, in quotes.
pub fn quote(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        if c == '"' || c == '\\' {
            o.push('\\');
        }
        o.push(c);
    }
    o.push('"');
    o
}

/// Arguments written out for a message: words joined by one space,
/// `KEY=value`, a quoted value re-quoted with its escapes, a typed value as
/// it is written into a line, a classic line's word as `X10`. Only shown, or
/// `{args}` in a line of text, never lexed again (an unquoted
/// value holding a space would not read back as one word).
pub fn args_text(args: &[Arg]) -> String {
    args.iter()
        .map(|a| {
            let v = match &a.value {
                ArgValue::Quoted(s) => quote(s),
                v => v.text(),
            };
            match &a.key {
                Some(k) if matches!(a.value, ArgValue::Word(_)) => format!("{k}{v}"),
                Some(k) => format!("{k}={v}"),
                None => v,
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn run_time_args(cs: &[char], from: usize) -> Result<Vec<Arg>, String> {
    let ws = atoms(cs, from, false, true)
        .and_then(|a| words(&a, false))
        .map_err(|(_, m)| m)?;
    Ok(ws
        .into_iter()
        .map(|w| {
            let t = w.text().unwrap_or_default();
            Arg {
                key: w.key,
                value: if w.quoted {
                    ArgValue::Quoted(t)
                } else {
                    ArgValue::Text(t)
                },
            }
        })
        .collect())
}

/// The arguments of a run-time `KEY=VALUE ...` text (no command word):
/// comments removed, quoted values unquoted.
pub fn args(text: &str) -> Result<Vec<Arg>, String> {
    let cs: Vec<char> = text.chars().collect();
    run_time_args(&cs, 0)
}

/// A run-time line (console, file, batch, `job.start {"run"}`, a line a
/// macro yields), by its command word ([`classify`]).
#[derive(Clone, Debug, PartialEq)]
pub enum TextLine {
    /// A classic line (or an empty one): its text from the command word on,
    /// comments (`;`, `( ... )`, a `*` checksum) and stray `)` removed.
    Classic(String),
    /// A control word, a directive or an unknown extended-style word:
    /// its name (upper case).
    Word(String),
    /// A macro call: the macro's name and its arguments (or why they do
    /// not lex).
    Macro(String, Result<Vec<Arg>, String>),
    /// A built-in extended command and its arguments.
    Extended(String, Result<Vec<Arg>, String>),
}

/// The numbered command a classic line (from its command word on) names, in
/// its canonical form (`g01`, `G 1`, `G+1`: `G1`), and the text after it; `None`:
/// not a numbered command.
pub fn classic_name(text: &str) -> Option<(String, &str)> {
    let t = text.trim_start();
    let letter = t.chars().next().filter(char::is_ascii_alphabetic)?;
    let rest = t.get(1..)?.trim_start();
    // A tool number has no sign.
    let rest = match rest.strip_prefix('+') {
        Some(r) if !letter.eq_ignore_ascii_case(&'t') => r,
        _ => rest,
    };
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(rest.len());
    let (digits, after) = rest.split_at(end);
    if digits.is_empty() || after.starts_with('_') {
        return None;
    }
    let l = letter.to_ascii_uppercase();
    Some((
        match digits.parse::<u32>() {
            Ok(n) => format!("{l}{n}"),
            Err(_) => format!("{l}{digits}"),
        },
        after,
    ))
}

/// The words of a classic line: letters (upper case) and the text of
/// their numbers.
pub fn classic_words(s: &str) -> Result<Vec<(char, String)>, String> {
    let mut out: Vec<(char, String)> = Vec::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_whitespace() {
            continue;
        }
        if !c.is_ascii_alphabetic() {
            return Err(format!("unexpected `{c}`"));
        }
        let mut num = String::new();
        while let Some(&d) = chars.peek() {
            if d.is_ascii_digit() || d == '.' || d == '-' || d == '+' {
                num.push(d);
                chars.next();
            } else if d.is_whitespace() && num.is_empty() {
                chars.next();
            } else {
                break;
            }
        }
        out.push((c.to_ascii_uppercase(), num));
    }
    Ok(out)
}

/// The arguments of a numbered command a macro overrides, from the text
/// after its name: its letters, or `KEY=VALUE` when there is a `=` (how
/// front ends write every call of a macro).
pub fn classic_args(rest: &str) -> Result<Vec<Arg>, String> {
    if rest.contains('=') {
        return args(rest);
    }
    let mut out: Vec<Arg> = Vec::new();
    for (l, n) in classic_words(rest)? {
        out.push(Arg {
            key: Some(l.to_string()),
            value: ArgValue::Word(n),
        });
    }
    Ok(out)
}

/// Lex a run-time line: classify its word ([`classify`]; `names` with
/// the upper-case name), and for a macro or an extended command read its
/// arguments.
pub fn text_line(line: &str, names: &dyn Fn(&str) -> Option<Named>) -> TextLine {
    let cs: Vec<char> = line.chars().collect();
    // Without braces `head` cannot fail.
    let h = head(&cs, false).unwrap_or(Head {
        word_at: 0,
        lead: String::new(),
        next: Next::End,
        end: 0,
    });
    match classify(&h.lead, h.next, names) {
        Class::Macro(n) => TextLine::Macro(n, run_time_args(&cs, h.end)),
        Class::Extended(n) => TextLine::Extended(n, run_time_args(&cs, h.end)),
        Class::Control(n) | Class::Directive(n) | Class::Unknown(n) => TextLine::Word(n),
        Class::Classic | Class::Computed => TextLine::Classic(
            atoms(&cs, h.word_at, false, false)
                .unwrap_or_default()
                .iter()
                .filter_map(|a| match a.a {
                    A::Lit(')') => None,
                    A::Lit(c) | A::Esc(c) => Some(c),
                    _ => None,
                })
                .collect(),
        ),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::macros::Num;

    fn kv(s: &str) -> Vec<(Option<String>, ArgValue)> {
        args(s)
            .unwrap()
            .into_iter()
            .map(|a| (a.key, a.value))
            .collect()
    }

    fn t(k: &str, v: &str) -> (Option<String>, ArgValue) {
        (Some(k.into()), ArgValue::Text(v.into()))
    }

    fn q(k: &str, v: &str) -> (Option<String>, ArgValue) {
        (Some(k.into()), ArgValue::Quoted(v.into()))
    }

    #[test]
    fn the_user_examples() {
        assert_eq!(kv(r#"T="\"""#), vec![q("T", "\"")]);
        assert_eq!(kv(r#"T="Hello World""#), vec![q("T", "Hello World")]);
    }

    #[test]
    fn empty_escapes_and_several() {
        assert_eq!(kv(r#"T="""#), vec![q("T", "")]);
        assert_eq!(kv(r#"T="a\\b""#), vec![q("T", "a\\b")]);
        assert_eq!(
            kv(r#"A=1 T="x ; y ( z *" B=abc"#),
            vec![t("A", "1"), q("T", "x ; y ( z *"), t("B", "abc")]
        );
        // Unquoted values are as written; a `"` inside one is literal.
        assert_eq!(kv(r#"T=5" U=0.8"#)[0], t("T", "5\""));
        // A quote opens only after the key's `=`.
        assert_eq!(kv(r#"T=a="b""#), vec![t("T", "a=\"b\"")]);
        // Bare words are kept, as words.
        assert_eq!(
            kv("hi T=1"),
            vec![(None, ArgValue::Text("hi".into())), t("T", "1")]
        );
        // A key keeps its case; an empty value is a value.
        assert_eq!(kv("t= u=1"), vec![t("t", ""), t("u", "1")]);
    }

    #[test]
    fn comments_checksum_and_parens() {
        assert_eq!(kv(r#"T="a ; b (c)" ; real"#), vec![q("T", "a ; b (c)")]);
        assert_eq!(kv(r#"T=x ; "open"#), vec![t("T", "x")]);
        assert_eq!(kv(r#"(T=") T=1"#), vec![t("T", "1")]);
        assert_eq!(kv("FAN=part) S=1"), vec![t("FAN", "part"), t("S", "1")]);
        assert_eq!(kv("A=1*55 B=2"), vec![t("A", "1")]);
        assert_eq!(kv(r#"A="1*5""#), vec![q("A", "1*5")]);
        assert_eq!(kv("A=a(c)b"), vec![t("A", "ab")]);
    }

    #[test]
    fn errors() {
        let e = |s: &str| args(s).unwrap_err();
        assert!(e(r#"T="abc"#).contains("unterminated"));
        assert!(e(r#"T="a\nb""#).contains("unknown escape `\\n`"));
        assert!(e(r#"T="a\q""#).contains("unknown escape"));
        assert!(e(r#"T="a"b"#).contains("after the closing quote"));
        assert!(e(r#"T= "x""#).contains("no spaces around `=`"));
        assert!(e(r#"T ="x""#).contains("no spaces around `=`"));
        assert!(e("=1").contains("no spaces around `=`"));
        assert!(e(r#"a"b=1"#).contains("is not KEY=VALUE"));
        // `;` inside a quote is text, so the quote stays open.
        assert!(e(r#"T="open ; x"#).contains("unterminated"));
    }

    #[test]
    fn classify_words() {
        let mac = |n: &str| (n == "SAY" || n == "EXCLUDE_OBJECT_START").then_some(Named::Macro);
        let c = |s: &str| {
            let cs: Vec<char> = s.chars().collect();
            let h = head(&cs, true).unwrap();
            classify(&h.lead, h.next, &mac)
        };
        assert_eq!(c("G1 X1"), Class::Classic);
        assert_eq!(c("N10 G1"), Class::Classic);
        assert_eq!(c("g{n} X1"), Class::Classic);
        assert_eq!(c("M117 5\" nozzle"), Class::Classic);
        assert_eq!(c("say T=1"), Class::Macro("SAY".into()));
        assert_eq!(
            c("N5 SET_FAN_SPEED FAN=a"),
            Class::Extended("SET_FAN_SPEED".into())
        );
        // A macro or built-in word glued to another character is that
        // word (its arguments then do not lex); any other is classic.
        assert_eq!(
            c("SET_FAN_SPEED=3"),
            Class::Extended("SET_FAN_SPEED".into())
        );
        assert_eq!(c("SAY=3"), Class::Macro("SAY".into()));
        assert_eq!(c("FOO=3"), Class::Classic);
        assert_eq!(c("G 1 X1"), Class::Classic);
        // Comments before the word (and around a line number) are skipped.
        assert_eq!(
            c("(c) SET_FAN_SPEED"),
            Class::Extended("SET_FAN_SPEED".into())
        );
        assert_eq!(c("N5 (c)(d) SAY"), Class::Macro("SAY".into()));
        assert_eq!(c("(c)N5 G1"), Class::Classic);
        assert_eq!(c("(c) {c} T=1"), Class::Computed);
        assert_eq!(c("(c) IF {x}"), Class::Control("IF".into()));
        assert_eq!(c("(unterminated SAY"), Class::Classic);
        assert_eq!(c("FOO_BAR X=1"), Class::Unknown("FOO_BAR".into()));
        assert_eq!(
            c("EXCLUDE_OBJECT_START"),
            Class::Macro("EXCLUDE_OBJECT_START".into())
        );
        assert_eq!(c("ECHO a=\"b"), Class::Directive("ECHO".into()));
        assert_eq!(c("ECHO{x}"), Class::Directive("ECHO".into()));
        assert_eq!(c("IF{c}"), Class::Control("IF".into()));
        assert_eq!(c("{c} T=1"), Class::Computed);
        assert_eq!(c("N10 {c} T=1"), Class::Computed);
        assert_eq!(c("{p}_HEAT"), Class::Computed);
        assert_eq!(c("SET{x}"), Class::Computed);
        assert_eq!(c("G1{x}"), Class::Computed);
        assert_eq!(c("{{x}}"), Class::Classic);
        assert_eq!(c(""), Class::Classic);
        assert_eq!(c("; note"), Class::Classic);
        let cs: Vec<char> = "N10 {a}b{c};x".chars().collect();
        let h = head(&cs, true).unwrap();
        assert_eq!((h.word_at, h.end), (4, 11));
    }

    #[test]
    fn text_lines() {
        let mac = |n: &str| (n == "SAY").then_some(Named::Macro);
        let classic = |s: &str| TextLine::Classic(s.into());
        assert_eq!(text_line("G1 X1", &mac), classic("G1 X1"));
        assert_eq!(
            text_line(" N5 (a) G1 (b)X1) ; c *3", &mac),
            classic("G1 X1 ")
        );
        assert_eq!(text_line("(c)", &mac), classic(""));
        assert_eq!(text_line("ECHO hi", &mac), TextLine::Word("ECHO".into()));
        assert_eq!(
            text_line("SET_PRINT_STATS_INFO NAME=\"a", &mac),
            TextLine::Word("SET_PRINT_STATS_INFO".into())
        );
        assert!(matches!(
            text_line("(c) SAY T=1", &mac),
            TextLine::Macro(n, Ok(_)) if n == "SAY"
        ));
        assert_eq!(
            text_line("N3 say T=\"a b\" ; c", &mac),
            TextLine::Macro(
                "SAY".into(),
                Ok(vec![Arg {
                    key: Some("T".into()),
                    value: ArgValue::Quoted("a b".into())
                }])
            )
        );
        assert!(matches!(
            text_line("SET_FAN_SPEED FAN=\"x", &mac),
            TextLine::Extended(n, Err(_)) if n == "SET_FAN_SPEED"
        ));
        // Braces are text at run time.
        assert_eq!(
            text_line("SAY T=\"a{b\"", &mac),
            TextLine::Macro(
                "SAY".into(),
                Ok(vec![Arg {
                    key: Some("T".into()),
                    value: ArgValue::Quoted("a{b".into())
                }])
            )
        );
    }

    #[test]
    fn body_atoms() {
        let cs: Vec<char> = r#"T="a{x}\"{{" U={y} V=a{{b ; c"#.chars().collect();
        let ws = words(&atoms(&cs, 0, true, true).unwrap(), true).unwrap();
        assert_eq!(ws.len(), 3);
        assert!(ws[0].quoted);
        assert_eq!(
            ws[0].value,
            vec![
                Piece::Text("a".into()),
                Piece::Expr("x".into(), 5),
                Piece::Text("\"{".into())
            ]
        );
        assert_eq!(ws[1].value, vec![Piece::Expr("y".into(), 16)]);
        assert_eq!(ws[2].text().unwrap(), "a{b");
        // In a body `*` outside quotes and braces is an error.
        let cs: Vec<char> = "T=a*2".chars().collect();
        assert!(words(&atoms(&cs, 0, true, true).unwrap(), true).is_err());
        // A `;` inside an expression is the expression's.
        let cs: Vec<char> = r#"T={";"} ; c"#.chars().collect();
        let ws = words(&atoms(&cs, 0, true, true).unwrap(), true).unwrap();
        assert_eq!(ws[0].value, vec![Piece::Expr("\";\"".into(), 3)]);
        // An escape before an expression is an error.
        let cs: Vec<char> = r#"T="\{x}""#.chars().collect();
        assert!(atoms(&cs, 0, true, true).is_err());
    }

    #[test]
    fn text_form_of_plain_args_reads_back() {
        let a = vec![
            Arg {
                key: Some("T".into()),
                value: ArgValue::Quoted("a \" b ; c\\".into()),
            },
            Arg {
                key: Some("N".into()),
                value: ArgValue::Typed(Value::Number(Num::int(5))),
            },
            Arg {
                key: None,
                value: ArgValue::Text("X1".into()),
            },
        ];
        let back = args(&args_text(&a)).unwrap();
        assert_eq!(back[0], a[0]);
        assert_eq!(back[1].value, ArgValue::Text("5".into()));
        assert_eq!(back[2], a[2]);
    }

    /// A small deterministic fuzz: random lines from an alphabet of the
    /// syntax characters never panic any entry point, and a quoted value
    /// of any text written by [`quote`] reads back as that text.
    #[test]
    fn fuzz_never_panics_and_quotes_round_trip() {
        const ALPHA: &[char] = &[
            'a', 'B', '1', '_', ' ', '=', '"', '\\', ';', '(', ')', '*', '{', '}', 'N', 'G', 'é',
            '\t',
        ];
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for _ in 0..20_000 {
            let n = (next() % 16) as usize;
            let s: String = (0..n)
                .map(|_| ALPHA[(next() % ALPHA.len() as u64) as usize])
                .collect();
            let cs: Vec<char> = s.chars().collect();
            let _ = text_line(&s, &|n| (n == "A").then_some(Named::Macro));
            let _ = args(&s);
            if let Ok(h) = head(&cs, true) {
                let _ = classify(&h.lead, h.next, &|_| None);
                for q in [false, true] {
                    if let Ok(a) = atoms(&cs, h.end, true, q) {
                        let _ = words(&a, true);
                        let _ = show(&a);
                    }
                }
            }
            // Any text survives being quoted and read back.
            let v = s.replace(['\t'], " ");
            let line = format!("K={}", quote(&v));
            assert_eq!(
                args(&line).unwrap(),
                vec![Arg {
                    key: Some("K".into()),
                    value: ArgValue::Quoted(v.clone())
                }],
                "{line}"
            );
        }
    }
}
