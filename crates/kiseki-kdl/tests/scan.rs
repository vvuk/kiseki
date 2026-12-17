// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki_kdl::scan` against the `kdl` crate's parser on generated text,
//! and `parse_kdl` on text that overflows the parser's stack.
//!
//! The scan must accept only text the parser reads without an error (an
//! error is where the parser recurses without bound), and should refuse
//! little that it reads.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
// The raw parser, on purpose, in a thread with a stack large enough for it.
#![allow(clippy::disallowed_methods)]

use kiseki_kdl::{ParseError, parse_kdl, scan::scan};

const TOKENS: &[&str] = &[
    "a",
    "b-c",
    "\"s\"",
    "\"x\\ny\"",
    "#\"r\"#",
    "##\"q\"#\"##",
    "1",
    "-2",
    "1.5",
    "1e3",
    "0x1F",
    "#true",
    "#null",
    "#inf",
    "(t)",
    "=",
    " ",
    " ",
    " ",
    "\n",
    "\n",
    ";",
    "{",
    "}",
    "/-",
    "//c\n",
    "/*c*/",
    "/*",
    "*/",
    "\\\n",
    "\"\"\"\n  m\n  \"\"\"",
    "#\"\"\"\n x\n \"\"\"#",
    "\"",
    "#",
    "x=1",
    "\t",
    "1x",
    ".5",
    "true",
    "(",
    ")",
    "\\",
    "-",
    ".",
    "\u{a0}",
    "é",
    "\r\n",
    "\"\\u{41}\"",
    "\"\\q\"",
    "+",
    "1_0",
    "0b",
    "k=(u8)2",
];

/// A deterministic generator (no dependency, same text on every run).
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize
    }
}

fn texts(n: usize) -> Vec<String> {
    let mut r = Lcg(0x5eed);
    (0..n)
        .map(|_| {
            let len = 1 + r.next() % 24;
            (0..len).map(|_| TOKENS[r.next() % TOKENS.len()]).collect()
        })
        .collect()
}

/// Run `f` on a thread with a 256 MiB stack: the raw parser recurses once
/// per character it skips after an error, and these texts are short.
fn big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap()
}

#[test]
fn what_the_scan_accepts_the_parser_reads_without_error() {
    let (accepted, refused_valid, rejected) = big_stack(|| {
        let mut accepted = 0usize;
        let mut refused_valid = Vec::new();
        let mut rejected = 0usize;
        for t in texts(15_000) {
            let parsed = kiseki_kdl::kdl::KdlDocument::parse_v2(&t);
            match scan(&t) {
                Ok(()) => {
                    assert!(
                        parsed.is_ok(),
                        "the scan accepted text the parser refuses: {t:?}\n{parsed:?}"
                    );
                    accepted += 1;
                }
                Err(e) => {
                    rejected += 1;
                    if parsed.is_ok() {
                        refused_valid.push(format!("{t:?}: {}", e.message));
                    }
                }
            }
        }
        (accepted, refused_valid, rejected)
    });
    println!(
        "accepted {accepted}, rejected {rejected}, of those valid KDL {}",
        refused_valid.len()
    );
    for r in refused_valid.iter().take(40) {
        println!("  {r}");
    }
    assert!(accepted > 400, "the generator makes too little valid text");
    // The deliberate strict corners only (see the module docs of `scan`).
    let unexpected: Vec<_> = refused_valid.iter().filter(|r| !strict_corner(r)).collect();
    assert!(unexpected.is_empty(), "valid KDL refused: {unexpected:#?}");
}

/// A document of random nodes (valid KDL mostly), then one random change:
/// a character dropped or a token put in.
fn structured(r: &mut Lcg) -> String {
    const NAMES: &[&str] = &["a", "\"q n\"", "#\"r\"#", "x.y", "-", "é"];
    const VALUES: &[&str] = &[
        "1",
        "-2.5",
        "1e-3",
        "0xff",
        "#true",
        "#null",
        "\"s\"",
        "\"\\t\\u{41}\"",
        "#\"r\"#",
        "id",
        "(u8)7",
        "\"\"\"\n    m\n      n\n    \"\"\"",
        "#\"\"\"\n  raw\n  \"\"\"#",
    ];
    const SPACE: &[&str] = &[" ", "  ", "\t", " /*c*/ ", " \\\n  ", " \\ // c\n "];
    const ENDS: &[&str] = &["\n", ";", " // c\n", "\r\n"];
    let mut out = String::new();
    let mut depth = 0usize;
    for _ in 0..1 + r.next() % 12 {
        let ind = "  ".repeat(depth);
        out.push_str(&ind);
        if r.next().is_multiple_of(6) {
            out.push_str("/-");
        }
        if r.next().is_multiple_of(8) {
            out.push_str("(t)");
        }
        out.push_str(NAMES[r.next() % NAMES.len()]);
        for _ in 0..r.next() % 4 {
            out.push_str(SPACE[r.next() % SPACE.len()]);
            if r.next().is_multiple_of(7) {
                out.push_str("/-");
            }
            if r.next().is_multiple_of(3) {
                out.push_str("k=");
            }
            out.push_str(VALUES[r.next() % VALUES.len()]);
        }
        match r.next() % 5 {
            0 if depth < 4 => {
                out.push_str(" {\n");
                depth += 1;
                continue;
            }
            1 => out.push_str(" /-{ z 1 }"),
            _ => {}
        }
        out.push_str(ENDS[r.next() % ENDS.len()]);
        if depth > 0 && r.next().is_multiple_of(3) {
            depth -= 1;
            out.push_str(&"  ".repeat(depth));
            out.push_str("}\n");
        }
    }
    for _ in 0..depth {
        out.push_str("}\n");
    }
    let chars: Vec<char> = out.chars().collect();
    let at = r.next() % (chars.len() + 1);
    match r.next() % 3 {
        0 if at < chars.len() => chars
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != at)
            .map(|(_, c)| *c)
            .collect(),
        1 => {
            let mut s: String = chars[..at].iter().collect();
            s.push_str(TOKENS[r.next() % TOKENS.len()]);
            s.extend(&chars[at..]);
            s
        }
        _ => out,
    }
}

/// Valid KDL the scan refuses on purpose: the corners named in its
/// module docs, and what the parser reads more loosely than KDL v2 has it
/// (a keyword with something right after it, a node right after a `/-`
/// block, `/-` on `/-`), and a `/-` inside a part already commented out
/// with `/-` (the parser's running time doubles per such level).
fn strict_corner(r: &str) -> bool {
    [
        "`;` after a node commented out",
        "`+inf`",
        "line continuation inside a multi-line string",
        "right after `#",
        "not a keyword",
        "the node ends after its child block",
        "`/-` on a `/-`",
        "already commented out with `/-`",
    ]
    .iter()
    .any(|c| r.contains(c))
}

#[test]
fn near_valid_text_scan_and_parser_agree() {
    const N: usize = 5_000;
    let (accepted, mismatches) = big_stack(|| {
        let mut r = Lcg(0xfeed);
        let mut accepted = 0usize;
        let mut mismatches = Vec::new();
        for _ in 0..N {
            let t = structured(&mut r);
            let parsed = kiseki_kdl::kdl::KdlDocument::parse_v2(&t);
            match scan(&t) {
                Ok(()) => {
                    assert!(
                        parsed.is_ok(),
                        "the scan accepted text the parser refuses: {t:?}\n{parsed:?}"
                    );
                    accepted += 1;
                }
                Err(e) if parsed.is_ok() => mismatches.push(format!("{t:?}: {}", e.message)),
                Err(_) => {}
            }
        }
        (accepted, mismatches)
    });
    println!(
        "accepted {accepted} of {N}, valid but refused {}",
        mismatches.len()
    );
    for m in mismatches.iter().take(40) {
        println!("  {m}");
    }
    assert!(
        accepted > N / 4,
        "the generator makes too little valid text"
    );
    let unexpected: Vec<_> = mismatches.iter().filter(|r| !strict_corner(r)).collect();
    assert!(unexpected.is_empty(), "valid KDL refused: {unexpected:#?}");
}

/// Text the raw parser overflows a 2 MiB stack on (the size of the
/// daemon's threads) gives an error, in a 2 MiB stack.
#[test]
fn parse_kdl_does_not_overflow_on_hostile_text() {
    let n = 20_000;
    let cases = [
        format!("{}{}", "a{".repeat(n), "}".repeat(n)),
        format!("a {}b", "/-".repeat(n)),
        format!("{}a", "(t)".repeat(n)),
        "/-/*x*/".repeat(n),
        format!("a \"\"\"\n\\\"\"\"\n{}", "a{".repeat(n)),
        format!("a \"\"\"{}", "a{".repeat(n)),
        format!("a \"\\{}", "\n a{".repeat(n)),
        format!("/*{}*/ a 1", "*".repeat(n)),
        format!("/*{}*/ a 1", "a/".repeat(n)),
        format!("a \"{}", "a{".repeat(n)),
        "= ".repeat(n),
        "1 ".repeat(n),
        "} ".repeat(n),
    ];
    for c in cases {
        let head: String = c.chars().take(24).collect();
        let r = std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || parse_kdl(&c).map(|_| ()))
            .unwrap()
            .join()
            .unwrap();
        assert!(
            matches!(r, Err(ParseError::TooDeep(_) | ParseError::Refused(..))),
            "{head:?}...: {r:?}"
        );
    }
}

/// The deepest text accepted, with a block comment as long as accepted
/// at the bottom, parses in a 2 MiB stack (debug build).
#[test]
fn the_deepest_accepted_text_parses_in_a_small_stack() {
    let d = kiseki_kdl::MAX_DEPTH;
    let comment = format!(
        "/*{}*/",
        "*".repeat(kiseki_kdl::scan::MAX_COMMENT_PARTS - 2)
    );
    let t = format!("{}{comment} x 1\n{}", "a {\n".repeat(d), "}\n".repeat(d));
    let r = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || parse_kdl(&t).map(|_| ()))
        .unwrap()
        .join()
        .unwrap();
    assert!(r.is_ok(), "{r:?}");
}

/// Nesting patterns for the running-time test: the text opened once per
/// level and closed once per level (each opens one block), and whether
/// the pattern puts a `/-` inside a part already commented out (the scan
/// then accepts it at most once).
const NESTING: &[(&str, &str, &str, bool)] = &[
    ("plain blocks", "a {\n", "}\n", false),
    ("/- child block, no real block", "a /-{\ny 1\n", "}\n", true),
    (
        "/- child block, then a real one",
        "a /-{ z 1 } {\n",
        "}\n",
        false,
    ),
    (
        "/- child block on a node in a /- block",
        "a /-{\nb /-{\n",
        "}\n}\n",
        true,
    ),
    (
        "/- entries, then a real block",
        "a /-1 /-k=2 /-(t)3 {\n",
        "}\n",
        false,
    ),
    ("/- node, last in its block", "y 1\n/-a {\n", "}\n", true),
    ("/- node, first in its block", "/-a {\n", "}\n", true),
    ("/- node with /- entries", "/-a /-1 {\n", "}\n", true),
    (
        "/- node, last in a /- child block",
        "a /-{\ny 1\n/-b {\n",
        "}\n}\n",
        true,
    ),
    (
        "real node, a /- node last at every level",
        "a {\n",
        "}\n/-z { w 1 }\n",
        false,
    ),
    (
        "real block, then a /- block",
        "a {\n",
        "} /-{ w 1 }\n",
        false,
    ),
    (
        "/- siblings at every level",
        "s /-1 /-{ w 1 }\n/-t { u 1 }\na {\n",
        "}\n/-v 1\n",
        false,
    ),
    (
        "block comments mixed in",
        "/* c /* n */ */ a /*c*/ /-/*c*/{ w /*c*/ 1 } /* */ {\n",
        "} /* c */\n/-/* c */z 1\n",
        false,
    ),
    (
        "block comments, /- inside /-",
        "a /-/*c*/{ /* c */ b /-/**/1 {\n",
        "}\n}\n",
        true,
    ),
    ("type annotations", "(t)a (t)1 k=(t)2 {\n", "}\n", false),
];

/// The text for a pattern repeated `d` times, padded with plain blocks
/// outside and inside to the scan's depth limit.
fn nested(open: &str, close: &str, d: usize) -> String {
    let opens = open.matches('{').count() - open.matches("{ ").count();
    let levels = d * opens.max(1);
    let pad = kiseki_kdl::MAX_DEPTH.saturating_sub(levels);
    let (outer, inner) = (pad / 2, pad - pad / 2);
    format!(
        "{}{}{}x 1\n{}{}{}",
        "r {\n".repeat(outer),
        open.repeat(d),
        "q {\n".repeat(inner),
        "}\n".repeat(inner),
        close.repeat(d),
        "}\n".repeat(outer),
    )
}

/// Everything the scan accepts parses in time linear in the text: for
/// each nesting pattern, the deepest text the scan accepts parses within
/// a small bound in a debug build. The parser reads some parts commented
/// out with `/-` twice; nested, its time doubled per level (depth 19, 150
/// bytes: 20 s in release), which the scan now refuses.
#[test]
fn the_deepest_accepted_text_of_every_nesting_pattern_parses_quickly() {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    // Measured: the slowest pattern takes about 20 ms in a debug build.
    const BOUND: Duration = Duration::from_millis(500);
    // A hang is a failure, not a stuck test.
    const GIVE_UP: Duration = Duration::from_secs(20);
    for &(name, open, close, nests_sd) in NESTING {
        // The deepest repetition the scan accepts (an iteration cap of
        // the depth limit).
        let deepest = (0..=kiseki_kdl::MAX_DEPTH)
            .rev()
            .find(|&d| scan(&nested(open, close, d)).is_ok())
            .unwrap();
        if nests_sd {
            assert!(deepest <= 1, "{name}: accepted {deepest} levels");
        } else {
            assert!(deepest >= 8, "{name}: accepted only {deepest} levels");
        }
        let t = nested(open, close, deepest);
        let len = t.len();
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || {
                let t0 = Instant::now();
                let r = parse_kdl(&t).map(|_| ());
                let _ = tx.send((r, t0.elapsed()));
            })
            .unwrap();
        let (r, took) = rx
            .recv_timeout(GIVE_UP)
            .unwrap_or_else(|_| panic!("{name}: no result after {GIVE_UP:?}"));
        println!("{name}: {deepest} levels, {len} bytes, {took:?}");
        assert!(r.is_ok(), "{name}: {r:?}");
        assert!(took < BOUND, "{name}: {took:?} for {len} bytes");
    }
}

/// Flat texts of about 512 KiB (the largest file the daemon reads): the
/// scan's and the parser's times, for the report (not a check; run by
/// hand with `--run-ignored only --no-capture`).
#[test]
#[ignore = "a measurement"]
fn flat_texts_at_the_file_limit() {
    use std::time::Instant;
    let mut rows: Vec<(String, Vec<String>)> = Vec::new();
    for n in [128 * 1024, 512 * 1024] {
        let fill = |unit: &str| unit.repeat(n / unit.len());
        let x = "x".repeat(n - 16);
        let cases: Vec<(&str, String)> = vec![
            ("spaces", format!("a{}1\n", fill(" "))),
            ("newlines", format!("a 1{}b 2\n", fill("\n"))),
            ("line comments", fill("// comment\n")),
            ("one line comment", format!("//{x}\na 1\n")),
            ("one block comment", format!("/*{x}*/a 1\n")),
            ("block comments", format!("a {}1\n", fill("/* c */ "))),
            ("line continuations", format!("a {}1\n", fill("\\\n "))),
            ("one quoted string", format!("a \"{x}\"\n")),
            ("one escaped string", format!("a \"{}\"\n", fill("\\n"))),
            ("one raw string", format!("a #\"{x}\"#\n")),
            (
                "raw string, near-closes",
                format!(
                    "a {h}\"{}\"{h}\n",
                    fill(&format!("\"{}x", "#".repeat(99))),
                    h = "#".repeat(100)
                ),
            ),
            (
                "multi-line string",
                format!("a \"\"\"\n{}  \"\"\"\n", fill("  line\n")),
            ),
            ("one identifier", format!("a {x}\n")),
            ("one number, digits", format!("a {}1\n", fill("0"))),
            ("one number, fraction", format!("a 1.{}\n", fill("0"))),
            ("one number, underscores", format!("a 1{}\n", fill("_"))),
            ("entries", format!("a {}\n", fill("1 "))),
            ("string entries", format!("a {}\n", fill("\"s\" "))),
            ("properties, one key", format!("a {}\n", fill("k=1 "))),
            ("properties, distinct keys", {
                let mut s = String::from("a ");
                let mut i = 0;
                while s.len() < n {
                    s.push_str(&format!("k{i}=1 "));
                    i += 1;
                }
                s + "\n"
            }),
            ("/- entries", format!("a {}\n", fill("/-1 "))),
            ("/- blocks", format!("a {}\n", fill("/-{ } "))),
            ("type annotations", format!("a {}\n", fill("(t)1 "))),
            ("siblings", fill("a 1\n")),
            (
                "children of one node",
                format!("r {{\n{}}}\n", fill("a 1\n")),
            ),
            (
                "/- siblings after a real one",
                format!("y 1\n{}", fill("/-a 1\n")),
            ),
            (
                "/- siblings with blocks",
                format!("y 1\n{}", fill("/-a { b 1 }\n")),
            ),
            ("nested blocks, repeated", fill("a { b { c { d 1 } } }\n")),
        ];
        for (k, (name, t)) in cases.into_iter().enumerate() {
            let len = t.len();
            let t0 = Instant::now();
            let s = scan(&t);
            let ts = t0.elapsed();
            let (r, tp) = big_stack(move || {
                let t0 = Instant::now();
                let r = parse_kdl(&t).map(|_| ());
                (r, t0.elapsed())
            });
            let res = match (&s, &r) {
                (Ok(()), Ok(())) => String::new(),
                (Err(e), _) => format!(" (scan: {:.60})", e.message),
                (_, Err(e)) => format!(" (parse: {:.60})", format!("{e:?}")),
            };
            if rows.len() <= k {
                rows.push((name.to_string(), Vec::new()));
            }
            rows[k].1.push(format!("{len} | {ts:.1?} | {tp:.1?}{res}"));
        }
    }
    println!("| text | bytes | scan | parse_kdl | bytes | scan | parse_kdl |");
    println!("|---|---|---|---|---|---|---|");
    for (name, cols) in rows {
        println!("| {name} | {} |", cols.join(" | "));
    }
}
