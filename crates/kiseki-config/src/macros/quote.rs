//! Quoted parameter values: `KEY="text with spaces"`.
//!
//! A `"` opens a quoted value only right after the `=` of a `KEY=VALUE`
//! word, and only on lines whose command takes `KEY=VALUE` parameters
//! (an extended command or a macro; see [`quotes_apply`]). Inside the
//! quotes a space, `;`, `(` and `*` are ordinary characters; `\"` is a
//! `"` and `\\` a `\`; any other `\` sequence is an error. Classic
//! G-code lines (`G1`, `M117`) never have quotes: a `"` there is an
//! ordinary character, as it always was.

/// The directive words whose text is free text, never parameters.
const FREE_TEXT: [&str; 3] = ["ECHO", "ABORT", "PROGRESS"];

/// Whether quoting applies to `line`: its command word (after an optional
/// `N` line number) is an extended name or a macro, not a classic
/// letter-and-number word, and not a free-text directive.
pub fn quotes_apply(line: &str) -> bool {
    let t = line.trim_start();
    let t = if t.starts_with(['N', 'n']) && t[1..].starts_with(|c: char| c.is_ascii_digit()) {
        t[1..]
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .trim_start()
    } else {
        t
    };
    let word: String = t
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    !word.is_empty()
        && word.starts_with(|c: char| c.is_ascii_alphabetic())
        && !super::number_form(&word)
        && !FREE_TEXT.contains(&word.to_ascii_uppercase().as_str())
}

/// Quote state of a line read one character at a time (outside `{}`).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct QScan {
    prev_eq: bool,
    inq: bool,
    esc: bool,
}

impl QScan {
    /// Feed `c`; true when `c` is part of a quoted value (its quotes
    /// included). An unknown escape is an error.
    pub(crate) fn feed(&mut self, c: char) -> Result<bool, String> {
        if self.inq {
            if self.esc {
                self.esc = false;
                if c != '"' && c != '\\' {
                    return Err(bad_escape(c));
                }
            } else if c == '\\' {
                self.esc = true;
            } else if c == '"' {
                self.inq = false;
            }
            self.prev_eq = false;
            return Ok(true);
        }
        if c == '"' && self.prev_eq {
            self.inq = true;
            self.prev_eq = false;
            return Ok(true);
        }
        self.prev_eq = c == '=';
        Ok(false)
    }

    /// Inside a quoted value now.
    pub(crate) fn inside(&self) -> bool {
        self.inq
    }

    /// An `{expression}` was passed (it is not an `=`).
    pub(crate) fn expr(&mut self) {
        self.prev_eq = false;
    }

    /// Error if a quote is still open.
    pub(crate) fn finish(&self) -> Result<(), String> {
        if self.inq {
            Err(UNTERMINATED.into())
        } else {
            Ok(())
        }
    }
}

const UNTERMINATED: &str = "unterminated quoted value (a `\"` after `=` needs its closing `\"`)";

fn bad_escape(c: char) -> String {
    format!("unknown escape `\\{c}` in a quoted value (only `\\\"` and `\\\\`)")
}

/// Comments removed (`;` to the end, `( ... )`, `*` checksum to the end)
/// from a line quoting applies to, the quoted values kept as written.
pub fn strip_comments(line: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut paren = false;
    let mut q = QScan::default();
    for c in line.chars() {
        if paren {
            if c == ')' {
                paren = false;
            }
            continue;
        }
        if q.feed(c)? {
            out.push(c);
            continue;
        }
        match c {
            ';' | '*' => break,
            '(' => paren = true,
            // A stray `)` is dropped, as on classic lines.
            ')' => {}
            c => out.push(c),
        }
    }
    q.finish()?;
    Ok(out)
}

/// A string as a quoted value: `"` and `\` escaped, in quotes.
pub fn quote(s: &str) -> String {
    format!("\"{}\"", escape(s))
}

/// `"` and `\` escaped (the text of a quoted value, without its quotes).
pub fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '"' || c == '\\' {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

/// A parameter value as given: a quoted value unquoted (`"a b"` -> `a b`,
/// `"\""` -> `"`), anything else as is.
pub fn unquote(v: &str) -> Result<String, String> {
    let Some(body) = v.strip_prefix('"') else {
        return Ok(v.to_string());
    };
    let mut out = String::new();
    let mut cs = body.chars();
    while let Some(c) = cs.next() {
        match c {
            '\\' => match cs.next() {
                Some(e @ ('"' | '\\')) => out.push(e),
                Some(e) => return Err(bad_escape(e)),
                None => return Err(UNTERMINATED.into()),
            },
            '"' => {
                let rest = cs.as_str();
                if !rest.is_empty() {
                    return Err(format!(
                        "`{rest}` after the closing quote of `{v}` (a quoted value ends at its quote)"
                    ));
                }
                return Ok(out);
            }
            c => out.push(c),
        }
    }
    Err(UNTERMINATED.into())
}

/// Split an expanded `KEY=VALUE ...` line (run time: console, file, or a
/// rendered macro body line) into its words at spaces outside quoted
/// values; the words as written. Braces mean nothing here: the line is
/// already expanded, and a `{` or `}` in it (quoted or not) is text.
pub fn split_words(args: &str) -> Result<Vec<String>, String> {
    split(args, false)
}

/// Split the `KEY=VALUE ...` text of a macro body line as written (load
/// time): like [`split_words`], but a `{...}` (outside or inside a quoted
/// value, string literals inside it included) is an expression and is
/// kept whole in its word; `{{` and `}}` are kept as written
/// (`super::braces`).
pub fn split_words_template(args: &str) -> Result<Vec<String>, String> {
    split(args, true)
}

fn split(args: &str, braces: bool) -> Result<Vec<String>, String> {
    let cs: Vec<char> = args.chars().collect();
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut q = QScan::default();
    let mut i = 0;
    while i < cs.len() {
        let (t, n) = if braces {
            super::braces::tok(&cs, i).map_err(|(_, m)| m)?
        } else {
            (
                super::braces::Tok::Lit {
                    c: cs[i],
                    escaped: false,
                },
                i + 1,
            )
        };
        match t {
            super::braces::Tok::Expr { .. } => {
                q.expr();
                cur.extend(&cs[i..n]);
            }
            super::braces::Tok::Lit { c, .. } => {
                let quoted = q.feed(c)?;
                if c.is_whitespace() && !quoted {
                    if !cur.is_empty() {
                        words.push(std::mem::take(&mut cur));
                    }
                } else {
                    // As written: `{{` stays doubled for the template.
                    cur.extend(&cs[i..n]);
                }
            }
        }
        i = n;
    }
    q.finish()?;
    if !cur.is_empty() {
        words.push(cur);
    }
    spacing(&words)?;
    Ok(words)
}

/// `K= "x"` and `K ="x"`: a space around the `=` of a quoted value.
fn spacing(words: &[String]) -> Result<(), String> {
    for (i, w) in words.iter().enumerate() {
        let prev = i.checked_sub(1).map(|p| words[p].as_str());
        let split_after = w.starts_with('"') && prev.is_some_and(|p| p.ends_with('='));
        if w.starts_with('=') || split_after {
            let shown = match prev {
                Some(p) => format!("{p} {w}"),
                None => w.clone(),
            };
            return Err(format!(
                "`{shown}`: no spaces around `=` (write `KEY=VALUE`, `KEY=\"text\"`)"
            ));
        }
    }
    Ok(())
}

/// `KEY=VALUE` words of a line quoting applies to, each value unquoted;
/// as `KEY=value` strings for parsers that split at `=` themselves.
pub fn plain_words(args: &str) -> Result<Vec<String>, String> {
    split_words(args)?
        .into_iter()
        .map(|w| match w.split_once('=') {
            Some((k, v)) => Ok(format!("{k}={}", unquote(v)?)),
            None => Ok(w),
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn kv(s: &str) -> Vec<(String, String)> {
        super::super::key_values(s)
            .unwrap()
            .into_iter()
            .map(|(k, v)| (k, unquote(&v).unwrap()))
            .collect()
    }

    #[test]
    fn the_user_examples() {
        assert_eq!(kv(r#"T="\"""#), vec![("T".into(), "\"".into())]);
        assert_eq!(
            kv(r#"T="Hello World""#),
            vec![("T".into(), "Hello World".into())]
        );
    }

    #[test]
    fn empty_escapes_and_several() {
        assert_eq!(kv(r#"T="""#), vec![("T".into(), String::new())]);
        assert_eq!(kv(r#"T="a\\b""#), vec![("T".into(), "a\\b".into())]);
        assert_eq!(
            kv(r#"A=1 T="x ; y ( z *" B=abc"#),
            vec![
                ("A".into(), "1".into()),
                ("T".into(), "x ; y ( z *".into()),
                ("B".into(), "abc".into())
            ]
        );
        // Unquoted values are as before; a `"` inside one is literal.
        assert_eq!(kv(r#"T=5" U=0.8"#)[0].1, "5\"");
    }

    #[test]
    fn errors() {
        assert!(
            super::super::key_values(r#"T="abc"#)
                .unwrap_err()
                .contains("unterminated")
        );
        assert!(
            unquote(r#""a\nb""#)
                .unwrap_err()
                .contains("unknown escape `\\n`")
        );
        assert!(super::super::key_values(r#"T="a\q""#).is_err());
        assert!(
            unquote(r#""a"b"#)
                .unwrap_err()
                .contains("after the closing quote")
        );
    }

    #[test]
    fn comments_and_quotes() {
        assert_eq!(
            strip_comments(r#"SAY T="a ; b (c)" ; real"#).unwrap(),
            r#"SAY T="a ; b (c)" "#
        );
        assert_eq!(strip_comments(r#"SAY T=x ; "open"#).unwrap(), "SAY T=x ");
        assert_eq!(strip_comments(r#"SAY (T=") T=1"#).unwrap(), "SAY  T=1");
        assert!(strip_comments(r#"SAY T="open ; x"#).is_err());
        assert!(quotes_apply("SAY T=1"));
        assert!(quotes_apply("N5 SET_FAN FAN=a"));
        assert!(!quotes_apply("M117 5\" nozzle"));
        assert!(!quotes_apply("G1 X1"));
        assert!(!quotes_apply("ECHO a=\"b"));
        // A stray `)` is dropped, as on classic lines.
        assert_eq!(
            strip_comments("SET_FAN FAN=part) S=1").unwrap(),
            "SET_FAN FAN=part S=1"
        );
    }

    #[test]
    fn round_trip() {
        for s in [
            "",
            "\"",
            "\\",
            "a b ; c ( d",
            "x\\\"y",
            "{",
            "}",
            "{\"",
            "a{b",
            "x} {y",
        ] {
            assert_eq!(unquote(&quote(s)).unwrap(), s);
            assert_eq!(kv(&format!("T={}", quote(s)))[0].1, s);
        }
    }
}
