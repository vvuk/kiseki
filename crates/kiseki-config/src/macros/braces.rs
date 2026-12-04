//! Braces in template text: the one scanner every macro body line, call
//! argument, `ECHO`/`ABORT`/`PROGRESS` text, `LET` value and expression
//! default goes through.
//!
//! - `{expr}` is an expression. Inside it the first `}` outside a string
//!   literal closes it; string literals may hold braces (`{"a}b"}`); a
//!   `{` outside a string literal is an error (expressions do not nest).
//! - `{{` is a literal `{`, `}}` a literal `}`.
//! - A `}` on its own, and a `{` without its `}`, are errors.
//!
//! Substituted values are never scanned again.

/// One token of template text, from `cs[i]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tok {
    /// A literal character; `escaped` when written doubled (`{{`, `}}`).
    Lit { c: char, escaped: bool },
    /// An expression: its source is `cs[start..end]`; the `}` is at `end`.
    Expr { start: usize, end: usize },
}

const LONE_CLOSE: &str = "`}` without an opening `{`; write `}}` for a literal `}`";
const UNCLOSED: &str = "`{` without `}`; write `{{` for a literal `{`";

/// The token at `cs[i]` (`i < cs.len()`) and the index after it; an
/// error is (char index, message).
pub(crate) fn tok(cs: &[char], i: usize) -> Result<(Tok, usize), (usize, String)> {
    match cs[i] {
        '{' if cs.get(i + 1) == Some(&'{') => Ok((
            Tok::Lit {
                c: '{',
                escaped: true,
            },
            i + 2,
        )),
        '{' => {
            let (mut instr, mut esc) = (false, false);
            let mut j = i + 1;
            while j < cs.len() {
                let c = cs[j];
                if instr {
                    if esc {
                        esc = false;
                    } else if c == '\\' {
                        esc = true;
                    } else if c == '"' {
                        instr = false;
                    }
                } else if c == '"' {
                    instr = true;
                } else if c == '}' {
                    return Ok((
                        Tok::Expr {
                            start: i + 1,
                            end: j,
                        },
                        j + 1,
                    ));
                } else if c == '{' {
                    return Err((j, "`{` inside `{}`: expressions do not nest braces".into()));
                }
                j += 1;
            }
            Err((i, UNCLOSED.into()))
        }
        '}' if cs.get(i + 1) == Some(&'}') => Ok((
            Tok::Lit {
                c: '}',
                escaped: true,
            },
            i + 2,
        )),
        '}' => Err((i, LONE_CLOSE.into())),
        c => Ok((Tok::Lit { c, escaped: false }, i + 1)),
    }
}

/// All tokens of `s`, each with the index it starts at.
pub(crate) fn tokens(s: &str) -> Result<Vec<(usize, Tok)>, (usize, String)> {
    let cs: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < cs.len() {
        let (t, n) = tok(&cs, i)?;
        out.push((i, t));
        i = n;
    }
    Ok(out)
}

/// What a whole piece of template text is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Whole {
    /// No expression: the text with `{{`/`}}` undone.
    Text(String),
    /// Exactly one `{expr}` and nothing else: the expression source and
    /// the char index of its first character.
    Expr(String, usize),
    /// Text and expressions mixed, or several expressions.
    Mixed,
}

/// Classify `s` (already trimmed by the caller if it wants).
pub(crate) fn whole(s: &str) -> Result<Whole, (usize, String)> {
    let ts = tokens(s)?;
    let cs: Vec<char> = s.chars().collect();
    match ts.as_slice() {
        [(0, Tok::Expr { start, end })] if *end + 1 == cs.len() => {
            Ok(Whole::Expr(cs[*start..*end].iter().collect(), *start))
        }
        _ if ts.iter().any(|(_, t)| matches!(t, Tok::Expr { .. })) => Ok(Whole::Mixed),
        _ => Ok(Whole::Text(
            ts.iter()
                .filter_map(|(_, t)| match t {
                    Tok::Lit { c, .. } => Some(*c),
                    Tok::Expr { .. } => None,
                })
                .collect(),
        )),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn text(s: &str) -> String {
        match whole(s).unwrap() {
            Whole::Text(t) => t,
            w => panic!("{w:?}"),
        }
    }

    #[test]
    fn escapes() {
        assert_eq!(text("a{{b}}c"), "a{b}c");
        assert_eq!(text("{{{{"), "{{");
        assert_eq!(text("}}"), "}");
        assert_eq!(text(r#"T="a{{b""#), r#"T="a{b""#);
    }

    #[test]
    fn expressions() {
        assert_eq!(whole("{a}").unwrap(), Whole::Expr("a".into(), 1));
        assert_eq!(
            whole(r#"{"a}b"}"#).unwrap(),
            Whole::Expr(r#""a}b""#.into(), 1)
        );
        assert_eq!(whole(r#"{"{"}"#).unwrap(), Whole::Expr(r#""{""#.into(), 1));
        assert_eq!(whole("x{a}").unwrap(), Whole::Mixed);
        assert_eq!(whole("{a}{b}").unwrap(), Whole::Mixed);
        // `{{a}}` is literal text, not an expression.
        assert_eq!(text("{{a}}"), "{a}");
        // An escaped brace right after an expression.
        let ts = tokens("{a}{{").unwrap();
        assert_eq!(ts.len(), 2);
    }

    #[test]
    fn errors() {
        let e = whole("a } b").unwrap_err();
        assert_eq!(e.0, 2);
        assert!(e.1.contains("write `}}`"));
        // `{a}}`: the first `}` closes; the second is alone.
        assert_eq!(whole("{a}}").unwrap_err().0, 3);
        assert!(whole("{a").unwrap_err().1.contains("without `}`"));
        assert!(whole("{a {b}}").unwrap_err().1.contains("do not nest"));
        // Quoted positions are the same rule.
        assert!(whole(r#"T="a}b""#).is_err());
        assert_eq!(text(r#"T="a}}b""#), r#"T="a}b""#);
    }
}
