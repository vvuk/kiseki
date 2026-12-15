// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Test config mode: `cargo fw build --test-config <test-config.kdl>`
//! (`docs/fw-test-configs-proposal.md` sections 3 and 4).
//!
//! A test config is a `.kdl` file whose first node is `test-build`. The
//! header names the board (`board=`, board mode) or a printer config and
//! device (`config=`, `device=`), the checks `scripts/check-fw.sh` runs on
//! the image (`clippy`, `tick-code`), cargo `features` and bench `set`
//! options. The rest of the file is board mode's config nodes.
//!
//! A thin layer: the header is checked, its span blanked (every later line
//! and column stays where it was), and an [`Args`] made that is exactly the
//! equivalent command line, which [`crate::plan::plan`] resolves as usual.
//! So the image's options and build hash are those of the `same as:` command.

use crate::args::{Args, bench_key, check_feature};
use crate::plan::{Plan, TestInfo, Where};
use kiseki_board::build_options::OptionKey;
use kiseki_board::build_target::ChipFamily;
use kiseki_kdl::Ctx;
use kiseki_kdl::kdl::{KdlNode, KdlValue};
use std::path::{Path, PathBuf};

/// The header node's name.
pub const HEADER: &str = "test-build";

/// What a test config builds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// `board=`: a board id, or a board file's absolute path.
    Board(String),
    /// `config=` (absolute path) and `device=`.
    Config(PathBuf, Option<String>),
}

/// A parsed test config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestConfig {
    /// The file (absolute).
    pub file: PathBuf,
    /// What it builds.
    pub source: Source,
    /// `clippy`.
    pub clippy: bool,
    /// `tick-code`.
    pub tick_code: bool,
    /// `features`.
    pub features: Vec<String>,
    /// `set` options, in order.
    pub options: Vec<(OptionKey, String)>,
    /// The file's text with the header blanked.
    pub body: String,
    /// The body's nodes, each on one line (for `same as:`).
    pub nodes: Vec<String>,
}

/// The test config `args` names (`--test-config FILE`), if it names one.
/// The file must exist and start with `test-build`. A printer config
/// (`--config`) that is a test config is refused with the flag to use.
pub fn detect(args: &Args, at: &Where) -> Result<Option<TestConfig>, String> {
    if args.board_mode || args.input.is_empty() {
        return Ok(None);
    }
    let p = PathBuf::from(&args.input);
    let p = if p.is_absolute() { p } else { at.cwd.join(p) };
    if !args.test_mode {
        // A test config given as the printer config: say so (a missing or
        // unreadable file is the printer-config loader's error).
        if let Ok(src) = std::fs::read_to_string(&p)
            && src.contains(HEADER)
            && let Ok(Some(_)) = parse(&p, &src)
        {
            return Err(format!(
                "`{}` is a test config: use `--test-config {}`",
                args.input, args.input
            ));
        }
        return Ok(None);
    }
    let src =
        std::fs::read_to_string(&p).map_err(|e| format!("no test config {}: {e}", p.display()))?;
    let p = std::fs::canonicalize(&p).unwrap_or(p);
    parse(&p, &src)?.map(Some).ok_or_else(|| {
        format!(
            "`{}` is not a test config: its first node must be `{HEADER}`",
            p.display()
        )
    })
}

/// Parse a test config's text (`file`: its absolute path); `None` when it is
/// not one (no `test-build` node, or not KDL).
pub fn parse(file: &Path, src: &str) -> Result<Option<TestConfig>, String> {
    let mut ctx = Ctx::new(file, src);
    let Some(doc) = kiseki_kdl::parse_document(&mut ctx) else {
        return Ok(None);
    };
    let nodes = doc.nodes();
    let Some(pos) = nodes.iter().position(|n| n.name().value() == HEADER) else {
        return Ok(None);
    };
    if pos != 0 {
        let o = ctx.origin(nodes[pos].span().offset());
        return Err(format!(
            "{o}: `{HEADER}` must be the first node of a test config"
        ));
    }
    if let Some(second) = nodes.iter().skip(1).find(|n| n.name().value() == HEADER) {
        let o = ctx.origin(second.span().offset());
        return Err(format!("{o}: one `{HEADER}` per file"));
    }
    let head = &nodes[0];
    let dir = file.parent().map(Path::to_path_buf).unwrap_or_default();
    let err = |ctx: &Ctx<'_>, off: usize, m: String| format!("{}: {m}", ctx.origin(off));

    let (mut board, mut config, mut device) = (None, None, None);
    for e in head.entries() {
        let off = e.span().offset();
        let Some(name) = e.name() else {
            return Err(err(
                &ctx,
                off,
                format!("`{HEADER}` takes no arguments (expected board=, config=, device=)"),
            ));
        };
        let name = name.value();
        let slot = match name {
            "board" => &mut board,
            "config" => &mut config,
            "device" => &mut device,
            _ => {
                return Err(err(
                    &ctx,
                    off,
                    format!(
                        "unknown property `{name}` of `{HEADER}`{} (expected board, config, device)",
                        mean(name, &["board", "config", "device"])
                    ),
                ));
            }
        };
        let KdlValue::String(v) = e.value() else {
            return Err(err(&ctx, off, format!("`{name}=` takes a string")));
        };
        if v.is_empty() {
            return Err(err(&ctx, off, format!("`{name}=` is empty")));
        }
        if slot.replace(v.clone()).is_some() {
            return Err(err(&ctx, off, format!("duplicate `{name}=`")));
        }
    }
    let hoff = head.span().offset();
    let source = match (board, config) {
        (Some(_), Some(_)) | (None, None) => {
            return Err(err(
                &ctx,
                hoff,
                format!("`{HEADER}` needs `board=` or `config=` (one of them)"),
            ));
        }
        (Some(b), None) => {
            if device.is_some() {
                return Err(err(
                    &ctx,
                    hoff,
                    "`device=` belongs to `config=`; board mode's device is `main`".into(),
                ));
            }
            if b.contains('/') || b.ends_with(".kdl") {
                Source::Board(dir.join(&b).display().to_string())
            } else {
                Source::Board(b)
            }
        }
        (None, Some(c)) => Source::Config(dir.join(c), device),
    };

    let mut t = TestConfig {
        file: file.to_path_buf(),
        source,
        clippy: false,
        tick_code: false,
        features: Vec::new(),
        options: Vec::new(),
        body: String::new(),
        nodes: Vec::new(),
    };
    for c in kiseki_kdl::children(head) {
        let n = c.name().value();
        let off = c.span().offset();
        let entries = c.entries();
        if c.children().is_some() {
            return Err(err(&ctx, off, format!("`{n}` takes no children")));
        }
        match n {
            "clippy" | "tick-code" => {
                if !entries.is_empty() {
                    return Err(err(&ctx, off, format!("`{n}` takes no value")));
                }
                let flag = if n == "clippy" {
                    &mut t.clippy
                } else {
                    &mut t.tick_code
                };
                if std::mem::replace(flag, true) {
                    return Err(err(&ctx, off, format!("duplicate `{n}`")));
                }
            }
            "features" => {
                if entries.is_empty() {
                    return Err(err(&ctx, off, "`features` needs one or more names".into()));
                }
                for e in entries {
                    let (None, KdlValue::String(f)) = (e.name(), e.value()) else {
                        return Err(err(
                            &ctx,
                            e.span().offset(),
                            "`features` takes strings (feature names)".into(),
                        ));
                    };
                    check_feature(f, "features").map_err(|m| err(&ctx, e.span().offset(), m))?;
                    if !t.features.contains(f) {
                        t.features.push(f.clone());
                    }
                }
            }
            "set" => {
                let vals: Vec<_> = entries.iter().filter(|e| e.name().is_none()).collect();
                if vals.len() != 2 || vals.len() != entries.len() {
                    return Err(err(
                        &ctx,
                        off,
                        "`set` takes a key and a value: set \"<key>\" <value>".into(),
                    ));
                }
                let KdlValue::String(k) = vals[0].value() else {
                    return Err(err(&ctx, off, "`set`: the key is a string".into()));
                };
                let hint = format!("write `firmware {{ {k} ... }}` in this file");
                let v = match vals[1].value() {
                    KdlValue::String(s) => s.clone(),
                    KdlValue::Integer(i) => {
                        let key = bench_key(k, "x", "set", &hint).map_err(|m| err(&ctx, off, m))?;
                        if !key.is_numeric() {
                            return Err(err(
                                &ctx,
                                off,
                                format!("`set \"{k}\"` takes a string: set \"{k}\" \"{i}\""),
                            ));
                        }
                        i.to_string()
                    }
                    _ => {
                        return Err(err(
                            &ctx,
                            off,
                            "`set`: the value is a string or an integer".into(),
                        ));
                    }
                };
                let key = bench_key(k, &v, "set", &hint).map_err(|m| err(&ctx, off, m))?;
                if t.options.iter().any(|(o, _)| *o == key) {
                    return Err(err(&ctx, off, format!("`set \"{k}\"` is given twice")));
                }
                t.options.push((key, v));
            }
            _ => {
                return Err(err(
                    &ctx,
                    off,
                    format!(
                        "unknown child `{n}` of `{HEADER}`{} (expected clippy, tick-code, features, set)",
                        mean(n, &["clippy", "tick-code", "features", "set"])
                    ),
                ));
            }
        }
    }
    let rest = &nodes[1..];
    if matches!(t.source, Source::Config(..))
        && let Some(n) = rest.first()
    {
        return Err(err(
            &ctx,
            n.span().offset(),
            "a printer-config test build takes no config nodes: edit the config, or use `board=`"
                .into(),
        ));
    }
    t.nodes = rest.iter().map(|n| one_line(src, n)).collect();
    // blank the header and its `;`, as board mode blanks the nodes it takes
    let mut body = src.to_string();
    let end = (hoff + head.span().len()).min(src.len());
    let after = &src[end..];
    let ws = after.len() - after.trim_start_matches([' ', '\t']).len();
    let end = if after[ws..].starts_with(';') {
        end + ws + 1
    } else {
        end
    };
    crate::board::blank(&mut body, hoff, end);
    t.body = body;
    Ok(Some(t))
}

/// A node's text on one line, rebuilt from the parsed node so that no
/// comment (`//`, `/* */`) or slashdashed part of the source survives into
/// the `same as:` line (where a `//` would comment out the rest of the
/// joined line): the name, its entries, children as ` { a; b; }`.
fn one_line(_src: &str, n: &KdlNode) -> String {
    let mut n = n.clone();
    n.clear_format_recursive();
    let mut out = String::new();
    write_one_line(&n, &mut out);
    out
}

fn write_one_line(n: &KdlNode, out: &mut String) {
    if let Some(t) = n.ty() {
        out.push_str(&format!("({t})"));
    }
    out.push_str(&n.name().to_string());
    for e in n.entries() {
        out.push(' ');
        if let Some(k) = e.name() {
            out.push_str(&format!("{k}="));
        }
        if let Some(t) = e.ty() {
            out.push_str(&format!("({t})"));
        }
        match e.value() {
            // quoted, as written in the repo's files (`Debug` escapes `"`,
            // `\` and control characters as KDL does)
            KdlValue::String(v) => out.push_str(&format!("{v:?}")),
            v => out.push_str(&v.to_string()),
        }
    }
    if let Some(c) = n.children() {
        out.push_str(" {");
        for (i, child) in c.nodes().iter().enumerate() {
            out.push_str(if i == 0 { " " } else { "; " });
            write_one_line(child, out);
        }
        out.push_str(" }");
    }
}

/// ` (did you mean `x`?)` or nothing.
fn mean(word: &str, names: &[&str]) -> String {
    kiseki_kdl::suggest(word, names.iter().copied())
        .map(|s| format!(" (did you mean `{s}`?)"))
        .unwrap_or_default()
}

/// Quote a word for a POSIX shell (single quotes) when it needs it.
pub fn shell_word(w: &str) -> String {
    if !w.is_empty()
        && w.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./=,:@".contains(&b))
    {
        w.to_string()
    } else {
        format!("'{}'", w.replace('\'', r"'\''"))
    }
}

/// A path as `same as:` writes it: relative to the repository when inside it.
fn show(p: &Path, repo: &Path) -> String {
    p.strip_prefix(repo)
        .map(|r| r.display().to_string())
        .unwrap_or_else(|_| p.display().to_string())
}

impl TestConfig {
    /// The equivalent command line (`same as:`).
    pub fn same_as(&self, repo: &Path) -> String {
        let mut v = vec!["cargo".to_string(), "fw".to_string(), "build".to_string()];
        match &self.source {
            Source::Board(b) => {
                v.push("--board".into());
                v.push(shell_word(&show(Path::new(b), repo)));
                for n in &self.nodes {
                    v.push("--config-node".into());
                    v.push(shell_word(n));
                }
            }
            Source::Config(c, d) => {
                v.push("--config".into());
                v.push(shell_word(&show(c, repo)));
                if let Some(d) = d {
                    v.push("--device".into());
                    v.push(shell_word(d));
                }
            }
        }
        if !self.features.is_empty() {
            v.push("--features".into());
            v.push(shell_word(&self.features.join(",")));
        }
        for (k, val) in &self.options {
            v.push("--set".into());
            v.push(shell_word(&format!("{}={val}", k.file_name())));
        }
        v.join(" ")
    }

    /// The equivalent [`Args`]: `args`'s own flags (print, clippy, out,
    /// flash, elf) on the file's board, nodes, features and options.
    pub fn args(&self, args: &Args) -> Args {
        let mut a = Args {
            print: args.print,
            clippy: args.clippy,
            out: args.out.clone(),
            flash: args.flash.clone(),
            elf: args.elf.clone(),
            force_rebuild: args.force_rebuild,
            features: self.features.clone(),
            options: self.options.clone(),
            ..Args::default()
        };
        match &self.source {
            Source::Board(b) => {
                a.input = b.clone();
                a.board_mode = true;
                a.test_layer = Some((self.file.clone(), self.body.clone()));
            }
            Source::Config(c, d) => {
                a.input = c.display().to_string();
                a.device = d.clone();
            }
        }
        a
    }
}

/// The flags a test config refuses: it names these itself.
fn refuse_flags(args: &Args, file: &Path) -> Result<(), String> {
    let given: Vec<&str> = [
        (args.board_mode, "--board"),
        (args.device.is_some(), "--device"),
        (!args.config_nodes.is_empty(), "--config-node"),
        (!args.options.is_empty(), "--set"),
        (!args.features.is_empty(), "--features"),
        (!args.board_dirs.is_empty(), "--board-dir"),
        (!args.include_dirs.is_empty(), "--include-dir"),
    ]
    .iter()
    .filter(|(on, _)| *on)
    .map(|(_, f)| *f)
    .collect();
    if given.is_empty() {
        return Ok(());
    }
    Err(format!(
        "`{}` is a test config: it names its board, nodes, features and bench options itself \
         (one source); drop {}",
        file.display(),
        given.join(", ")
    ))
}

/// The plan of a test config: the plan of its equivalent command, with the
/// test lines for `plan`.
pub fn plan(args: &Args, at: &Where, t: &TestConfig) -> Result<Plan, String> {
    refuse_flags(args, &t.file)?;
    let mut p = crate::plan::plan(&t.args(args), at)?;
    if t.tick_code && !matches!(p.target.family, ChipFamily::G0 | ChipFamily::F1) {
        return Err(format!(
            "{}: `tick-code`: the tick code guard covers the STM32G0 and STM32F1 images \
             (fw/check-tick-code.sh); board {} is not one",
            t.file.display(),
            p.board_id
        ));
    }
    p.test = Some(TestInfo {
        clippy: t.clippy,
        tick_code: t.tick_code,
        same_as: t.same_as(&at.repo),
    });
    Ok(p)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn p(src: &str) -> Result<Option<TestConfig>, String> {
        parse(Path::new("/r/fw/test-configs/x.kdl"), src)
    }

    fn e(src: &str) -> String {
        match p(src) {
            Err(e) => e,
            Ok(v) => panic!("expected an error, got {v:?}"),
        }
    }

    #[test]
    fn a_full_header() {
        let t = p("// c\ntest-build board=\"btt-ebb36-v1.2\" {\n    clippy\n    tick-code\n    features \"bench-stream\"\n    set \"step-mirror\" \"PB5\"\n    set \"steps-per-tick-limit\" 4\n}\nfirmware {\n    step-output \"precise-interrupt\"\n}\n")
            .unwrap()
            .unwrap();
        assert_eq!(t.source, Source::Board("btt-ebb36-v1.2".into()));
        assert!(t.clippy && t.tick_code);
        assert_eq!(t.features, ["bench-stream"]);
        assert_eq!(
            t.options,
            [
                (OptionKey::StepMirror, "PB5".into()),
                (OptionKey::StepsPerTickLimit, "4".into())
            ]
        );
        assert_eq!(t.nodes, ["firmware { step-output \"precise-interrupt\" }"]);
        // the header is blanked, the lines kept
        assert!(!t.body.contains("test-build"));
        assert_eq!(t.body.lines().count(), 11);
        assert_eq!(
            t.body.lines().nth(9),
            Some("    step-output \"precise-interrupt\"")
        );
    }

    #[test]
    fn paths_are_relative_to_the_file() {
        let t = p("test-build board=\"boards/x.board.kdl\"\n")
            .unwrap()
            .unwrap();
        assert_eq!(
            t.source,
            Source::Board("/r/fw/test-configs/boards/x.board.kdl".into())
        );
        let t = p("test-build config=\"../../configs/printers/a.kdl\" device=\"tool\"\n")
            .unwrap()
            .unwrap();
        assert_eq!(
            t.source,
            Source::Config(
                PathBuf::from("/r/fw/test-configs/../../configs/printers/a.kdl"),
                Some("tool".into())
            )
        );
        assert_eq!(
            t.same_as(Path::new("/r")),
            "cargo fw build --config fw/test-configs/../../configs/printers/a.kdl --device tool"
        );
    }

    #[test]
    fn not_a_test_config() {
        assert_eq!(p("format-version 1\n").unwrap(), None);
        assert_eq!(p("not kdl {").unwrap(), None);
    }

    #[test]
    fn errors_with_file_and_line() {
        let cases = [
            (
                "link \"usb\"\ntest-build board=\"b\"\n",
                "x.kdl:2:1: `test-build` must be the first node",
            ),
            (
                "test-build board=\"b\"\ntest-build board=\"b\"\n",
                "x.kdl:2:1: one `test-build` per file",
            ),
            ("test-build\n", "needs `board=` or `config=` (one of them)"),
            (
                "test-build board=\"b\" config=\"c.kdl\"\n",
                "needs `board=` or `config=` (one of them)",
            ),
            (
                "test-build board=\"b\" device=\"d\"\n",
                "`device=` belongs to `config=`; board mode's device is `main`",
            ),
            (
                "test-build bord=\"b\"\n",
                "unknown property `bord` of `test-build` (did you mean `board`?)",
            ),
            ("test-build \"b\"\n", "takes no arguments"),
            (
                "test-build board=\"b\" {\n    clipy\n}\n",
                "x.kdl:2:5: unknown child `clipy` of `test-build` (did you mean `clippy`?)",
            ),
            (
                "test-build board=\"b\" { clippy \"x\"; }\n",
                "`clippy` takes no value",
            ),
            (
                "test-build board=\"b\" { tick-code; tick-code; }\n",
                "duplicate `tick-code`",
            ),
            (
                "test-build board=\"b\" { features \"stm32h723zg\"; }\n",
                "chip features are chosen from the board's mcu",
            ),
            (
                "test-build board=\"b\" { features \"a b\"; }\n",
                "is not a feature name",
            ),
            (
                "test-build board=\"b\" { set \"nope\" \"1\"; }\n",
                "not an option (bench options:",
            ),
            (
                "test-build board=\"b\" { set \"burst-limit\" \"25\"; }\n",
                "was removed, renamed `steps-per-tick-limit`",
            ),
            (
                "test-build board=\"b\" { set \"watchdog\" \"off\"; }\n",
                "`watchdog` is a firmware option, not a bench option; it comes from the config (write `firmware { watchdog ... }` in this file)",
            ),
            (
                "test-build board=\"b\" { set \"step-mirror\" \"\"; }\n",
                "the value is empty",
            ),
            (
                "test-build board=\"b\" { set \"step-mirror\" \"A\"; set \"step-mirror\" \"B\"; }\n",
                "given twice",
            ),
            (
                "test-build board=\"b\" { set \"step-mirror\" 3; }\n",
                "takes a string",
            ),
            (
                "test-build config=\"c.kdl\"\nlink \"usb\"\n",
                "x.kdl:2:1: a printer-config test build takes no config nodes",
            ),
        ];
        for (src, want) in cases {
            let got = e(src);
            assert!(got.contains(want), "{src:?}: got {got:?}, want {want:?}");
        }
    }

    #[test]
    fn same_as_quotes_the_nodes() {
        let t = p("test-build board=\"btt-skr-mini-e3-v3.0\" { features \"bench-stream\"; set \"step-mirror\" \"PB5,PB8\"; }\ni2c-bus \"probe\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\"\nfirmware { step-output \"precise-interrupt\"; watchdog #false; }\n").unwrap().unwrap();
        assert_eq!(
            t.same_as(Path::new("/r")),
            "cargo fw build --board btt-skr-mini-e3-v3.0 --config-node 'i2c-bus \"probe\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\"' --config-node 'firmware { step-output \"precise-interrupt\"; watchdog #false }' --features bench-stream --set step-mirror=PB5,PB8"
        );
        assert_eq!(shell_word("it's"), r"'it'\''s'");
    }
}
