// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `gcode-macro` nodes: parsing, compiling, and every load error with its file
//! and line.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::macros::{CallStep, StepKind, Type, Value, ValueT, WordT, line, line::args};

/// A line calls a macro of the config.
fn calls(c: &kiseki_config::PrinterConfig, l: &str) -> bool {
    matches!(
        line::text_line(l, &|n| c.macros.named(n)),
        line::TextLine::Macro(..)
    )
}
use kiseki_config::*;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A config of the test fixture printer plus `extra`, written as
/// `top.kdl` beside `files`.
fn load(test: &str, extra: &str, files: &[(&str, &str)]) -> Result<PrinterConfig, Error> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("macros-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("macros")).unwrap();
    let top = format!("format-version 1\ninclude \"ender3-skr-mini-test-fixture.kdl\"\n{extra}");
    std::fs::write(dir.join("top.kdl"), top).unwrap();
    for (n, t) in files {
        std::fs::write(dir.join(n), t).unwrap();
    }
    PrinterConfig::load(
        dir.join("top.kdl"),
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            include_dirs: vec![root().join("configs/printers")],
            ..Default::default()
        },
    )
}

/// The one error of `extra`: (file name, line, column, message).
fn error(test: &str, extra: &str) -> (String, usize, usize, String) {
    error_files(test, extra, &[])
}

fn error_files(test: &str, extra: &str, files: &[(&str, &str)]) -> (String, usize, usize, String) {
    let e = match load(test, extra, files) {
        Ok(_) => panic!("{test}: expected an error"),
        Err(e) => e,
    };
    println!("{e}");
    let d = &e.0[0];
    let (l, c) = d.location.unwrap_or((0, 0));
    (
        d.file.file_name().unwrap().to_string_lossy().into(),
        l,
        c,
        format!("{}{}", d.message, d.help.clone().unwrap_or_default()),
    )
}

#[test]
fn a_macro_loads_and_compiles() {
    let c = load(
        "ok",
        r#"
gcode-macro "PRIME" {
    description "Prime line"
    param "LEN" type="number" default=30 min=1 max=200
    param "FAST" type="bool" default=#false
    param "X" type="number" default="{printer.config.axes.x.min + 5}"
    gcode """
        LET n=0 done=false
        WHILE {n < 3}
          IF {FAST}
            G1 X{X + n} F6000
          ELSEIF {n == 1}
            G1 X{X + n} F600 ; slow
          ELSE
            G1 X{X + n} (comment) F3000
          END
          LET n={n + 1}
        END
        ECHO primed {LEN} mm, hotend at {printer.heaters.hotend.target}
        """
}
gcode-macro "OTHER" restore-modes=#false visible=#false group="calibration" {
    gcode "PRIME LEN=5"
}
"#,
        &[],
    )
    .unwrap();
    let m = c.macros.get("PRIME").unwrap();
    assert_eq!(m.description, "Prime line");
    assert!(m.restore_modes);
    let o = c.macros.get("OTHER").unwrap();
    assert!(!o.restore_modes);
    // Front-end hints: hidden still callable.
    assert!(m.visible && m.group.is_none());
    assert!(!o.visible);
    assert_eq!(o.group.as_deref(), Some("calibration"));
    assert!(calls(&c, "OTHER"));
    assert_eq!(m.params[0].default_text.as_deref(), Some("30"));
    assert_eq!(
        m.params[2].default_text.as_deref(),
        Some("{printer.config.axes.x.min + 5}")
    );
    assert_eq!(m.params[1].ty, Type::Bool);
    assert_eq!(m.locals, vec!["n".to_string(), "done".to_string()]);
    // Lines are those of the config file.
    assert!(m.file.ends_with("top.kdl"));
    let first = &m.steps[0];
    assert_eq!(first.line, 10);
    assert!(matches!(first.kind, StepKind::Let(_)));
    assert!(matches!(m.steps.last().unwrap().kind, StepKind::Echo(_)));
    // Binding: case-insensitive keys, defaults, ranges.
    let v = m
        .bind(&args("len=12").unwrap(), |e| e.eval(&NoEnv))
        .unwrap();
    assert_eq!(
        v,
        vec![
            Value::Number(macros::Num::int(12)),
            Value::Bool(false),
            Value::Number(macros::Num::int(5))
        ]
    );
    assert!(
        m.bind(&args("LEN=0").unwrap(), |e| e.eval(&NoEnv))
            .unwrap_err()
            .contains("below its minimum 1")
    );
    assert!(
        m.bind(&args("FAST=1").unwrap(), |e| e.eval(&NoEnv))
            .unwrap_err()
            .contains("true or false")
    );
    assert!(
        m.bind(&args("SPEED=1").unwrap(), |e| e.eval(&NoEnv))
            .unwrap_err()
            .contains("unknown parameter `SPEED`")
    );
    assert!(calls(&c, "prime LEN=3"));
    assert!(calls(&c, "N10 (c) PRIME"));
    assert!(!calls(&c, "G1 X1"));
}

/// Every state
/// name is the object model's path; each old name is a load error that
/// names its new one (no aliases).
#[test]
fn state_names_are_the_object_models_and_old_ones_name_the_new() {
    let new = [
        ("printer.toolhead.position.x", Type::Number),
        ("printer.toolhead.position.e", Type::Number),
        ("printer.toolhead.live_position.z", Type::Number),
        ("printer.toolhead.homed.y", Type::Bool),
        ("printer.toolhead.homed.all", Type::Bool),
        ("printer.toolhead.homed.xy", Type::Bool),
        ("printer.toolheads.t0.homed.xz", Type::Bool),
        ("printer.homed.yz", Type::Bool),
        ("printer.homed.x", Type::Bool),
        ("printer.homed.z", Type::Bool),
        ("printer.homed.all", Type::Bool),
        ("printer.machine.state", Type::Str),
        ("printer.job.state", Type::Str),
        ("printer.job.objects.count", Type::Number),
        ("printer.job.objects.all.x.min", Type::Number),
        ("printer.job.objects.all.y.center", Type::Number),
        ("printer.job.objects.0.z.max", Type::Number),
        ("printer.motion.velocity", Type::Number),
        ("printer.motion.accel", Type::Number),
        ("printer.motion.square_corner_velocity", Type::Number),
        ("printer.motion.last_move.cruise", Type::Number),
    ];
    for (i, (n, ty)) in new.iter().enumerate() {
        // The second value type-checks only with the name's type.
        let use_ = match ty {
            Type::Number => "v + 1",
            Type::Bool => "not v",
            Type::Str => "v == printer.job.state",
        };
        let c = load(
            &format!("om0-new-{i}"),
            &format!("gcode-macro \"M\" {{\n    gcode \"LET v={{{n}}} w={{{use_}}}\"\n}}\n"),
            &[],
        )
        .unwrap_or_else(|e| panic!("{n}: {e}"));
        let m = c.macros.get("M").unwrap();
        let StepKind::Let(l) = &m.steps[0].kind else {
            panic!("{n}: not a LET")
        };
        let macros::Expr::State(r) = &l[0].1 else {
            panic!("{n}: not a state read: {:?}", l[0].1)
        };
        assert_eq!(r.name(), *n);
    }
    let old = [
        ("printer.position.x", "printer.toolhead.position.x"),
        ("printer.position.e", "printer.toolhead.position.e"),
        ("printer.now.position.z", "printer.toolhead.live_position.z"),
        ("printer.state", "printer.machine.state"),
        ("printer.toolhead.velocity", "printer.motion.velocity"),
        ("printer.toolhead.accel", "printer.motion.accel"),
        (
            "printer.toolhead.square_corner_velocity",
            "printer.motion.square_corner_velocity",
        ),
        (
            "printer.last_move.cruise",
            "printer.motion.last_move.cruise",
        ),
        (
            "printer.config.extruder.filament_diameter",
            "printer.toolhead.filament_diameter",
        ),
        (
            "printer.config.extruder.nozzle_diameter",
            "printer.toolhead.nozzle_diameter",
        ),
    ];
    for (i, (o, n)) in old.iter().enumerate() {
        let e = error(
            &format!("om0-old-{i}"),
            &format!("gcode-macro \"M\" {{\n    gcode \"ECHO {{{o}}}\"\n}}\n"),
        );
        assert!(e.3.contains(&format!("`{o}` is now `{n}`")), "{o}: {e:?}");
        // The error names the file, the body line and the column of the
        // name (review note 4; K-760).
        assert_eq!((e.0.as_str(), e.1, e.2), ("top.kdl", 4, 18), "{o}: {e:?}");
    }
    // Only the old leaves that were built name a new one; anything else
    // under an old prefix is an unknown name (review finding 1).
    for (i, o) in [
        "printer.homed",
        "printer.position.w",
        "printer.config.extruder.rotation_distance",
        "printer.last_move",
        "printer.now.position.e",
        "printer.job.objects",
        "printer.job.objects.all.w.min",
    ]
    .iter()
    .enumerate()
    {
        let e = error(
            &format!("om0-not-renamed-{i}"),
            &format!("gcode-macro \"M\" {{\n    gcode \"ECHO {{{o}}}\"\n}}\n"),
        );
        assert!(!e.3.contains("is now"), "{o}: {e:?}");
        assert!(
            e.3.contains(&format!("unknown printer name `{o}`")),
            "{o}: {e:?}"
        );
    }
}

struct NoEnv;
impl macros::Env for NoEnv {
    fn param(&self, _: usize) -> Value {
        Value::Number(macros::Num::int(0))
    }
    fn local(&self, _: usize) -> Option<Value> {
        None
    }
    fn state(&self, _: &macros::StateRef) -> Result<Value, String> {
        Err("none".into())
    }
}

/// A macro of an included file in another directory: its body file is
/// relative to that file, and its body's lines are that file's.
#[test]
fn a_macro_of_an_included_file_keeps_its_file() {
    let lib = "format-version 1\ngcode-macro \"T\" {\n    description \"x\"\n    gcode file=\"t.gcode\"\n}\ngcode-macro \"I\" {\n    gcode \"G1 Z{1 +}\"\n}\n";
    let ok_lib = lib.replace("{1 +}", "{1 + 1}");
    let top = "include \"macros/lib.kdl\"\n";
    let c = load(
        "inc-lib",
        top,
        &[("macros/lib.kdl", &ok_lib), ("macros/t.gcode", "G28\n")],
    )
    .unwrap();
    let t = c.macros.get("T").unwrap();
    assert!(t.file.ends_with("macros/t.gcode"), "{}", t.file.display());
    assert_eq!(t.description, "x");
    let i = c.macros.get("I").unwrap();
    assert!(i.file.ends_with("macros/lib.kdl"), "{}", i.file.display());
    assert_eq!(i.steps[0].line, 7);
    let e = error_files(
        "inc-lib-err",
        top,
        &[("macros/lib.kdl", lib), ("macros/t.gcode", "G28\n")],
    );
    assert_eq!((e.0.as_str(), e.1), ("lib.kdl", 7), "{e:?}");
}

#[test]
fn a_body_file_relative_to_the_config() {
    let c = load(
        "file",
        "gcode-macro \"T\" {\n    gcode file=\"macros/t.gcode\"\n}\n",
        &[("macros/t.gcode", "G28\nG1 Z{1 + 1}\n")],
    )
    .unwrap();
    let m = c.macros.get("T").unwrap();
    assert!(m.file.ends_with("macros/t.gcode"));
    assert_eq!(m.steps[1].line, 2);
    let e = error_files(
        "file-err",
        "gcode-macro \"T\" {\n    gcode file=\"macros/t.gcode\"\n}\n",
        &[("macros/t.gcode", "G28\n\nG1 Z{1 +}\n")],
    );
    assert_eq!((e.0.as_str(), e.1), ("t.gcode", 3), "{e:?}");
    assert_eq!(e.2, 9, "{e:?}");
    let e = error(
        "file-missing",
        "gcode-macro \"T\" {\n    gcode file=\"nope.gcode\"\n}\n",
    );
    assert!(e.3.contains("nope.gcode"), "{e:?}");
}

/// Every load error, with its line in the config (`top.kdl` line 3 is the
/// `gcode-macro` line, the body starts on line 5).
#[test]
fn load_errors_name_the_line() {
    let body = |b: &str| {
        format!(
            "gcode-macro \"M\" {{\n    gcode \"\"\"\n{b}\n        \"\"\"\n    param \"P\" type=\"number\" default=1\n}}\n"
        )
    };
    let cases: &[(&str, &str, usize, &str)] = &[
        ("unknown-name", "        G1 X{foo}", 5, "unknown name `foo`"),
        (
            "checksum-star",
            "        G1 X{P}*2",
            5,
            "starts a G-code checksum",
        ),
        // Definite assignment (review finding 3): a local set only on
        // some path is a load error at the read.
        (
            "unset-after-if",
            "        IF {P > 0}\n          LET a=1\n        END\n        ECHO {a + 1}",
            8,
            "local `a` may be read before a LET sets it",
        ),
        (
            "unset-after-while",
            "        WHILE {P > 5}\n          LET a=1\n        END\n        G1 X{a}",
            8,
            "local `a` may be read before a LET sets it",
        ),
        (
            "unset-one-branch",
            "        IF {P > 0}\n          LET a=1\n        ELSE\n          ECHO no\n        END\n        G1 X{a}",
            10,
            "local `a` may be read before a LET sets it",
        ),
        // A multi-assignment LET is left to right: a value cannot read a
        // local set later on the same line, and a later assignment of the
        // same line cannot change a local's type.
        (
            "let-reads-later",
            "        LET b={a + 1} a=1",
            5,
            "unknown name `a`",
        ),
        (
            "let-retypes-in-line",
            "        LET a=1 a=\"x\"",
            5,
            "its first LET",
        ),
        ("wrong-type", "        G1 X{1 and true}", 5, "needs a bool"),
        (
            "unknown-fn",
            "        G1 X{mn(1, 2)}",
            5,
            "unknown function `mn`",
        ),
        (
            "unknown-heater",
            "        G1 X{printer.heaters.extruder.temp}",
            5,
            "no heater named `extruder`",
        ),
        (
            "unknown-printer",
            "        G1 X{printer.speed}",
            5,
            "unknown printer name",
        ),
        (
            "bad-cond",
            "        IF {1}\n        END",
            5,
            "IF needs a bool",
        ),
        (
            "no-end",
            "        G28\n        IF {true}\n        G1 X1",
            6,
            "this IF has no END",
        ),
        (
            "no-end-while",
            "        WHILE {true}\n        IF {true}\n        END",
            5,
            "this WHILE has no END",
        ),
        (
            "stray-end",
            "        G28\n        END",
            6,
            "END without an open IF or WHILE",
        ),
        ("stray-else", "        ELSE", 5, "ELSE without an open IF"),
        (
            "elseif-after-else",
            "        IF {true}\n        ELSE\n        ELSEIF {true}\n        END",
            7,
            "ELSEIF after ELSE",
        ),
        (
            "let-spaces",
            "        LET layers = {1}",
            5,
            "remove the spaces around `=`",
        ),
        (
            "let-type",
            "        LET a=1\n        LET a=true",
            6,
            "is a number",
        ),
        ("let-word", "        LET a=word", 5, "is not a value"),
        ("let-param", "        LET P=1", 5, "is a parameter"),
        (
            "unknown-cmd",
            "        PRNT_START",
            5,
            "unknown command `PRNT_START`",
        ),
        (
            "lone-close",
            "        G1 X1 }",
            5,
            "`}` without an opening `{`; write `}}`",
        ),
        ("expr-then-close", "        G1 X{1}}", 5, "write `}}`"),
        ("echo-close", "        ECHO a } b", 5, "write `}}`"),
        ("let-close", "        LET s=\"a } b\"", 5, "write `}}`"),
        (
            "let-unquoted-mixed",
            "        LET s=a{1}b",
            5,
            "quote text with expressions",
        ),
        ("open-brace", "        G1 X{1", 5, "`{` without `}`"),
        ("nested-brace", "        G1 X{ {1} }", 5, "do not nest"),
        (
            "progress",
            "        PROGRESS layer {1}",
            5,
            "PROGRESS takes",
        ),
        (
            "unknown-param-call",
            "        MM FOO=1",
            5,
            "unknown parameter `FOO`",
        ),
        (
            "end-extra",
            "        IF {true}\n        END IF",
            6,
            "takes nothing after it",
        ),
        // A quoted LET value is always a string (user decision).
        (
            "let-quoted-expr-is-string",
            "        LET n=\"{P}\"\n        G1 X{n + 1}",
            6,
            "string",
        ),
        (
            "let-quoted-number-is-string",
            "        LET n=\"5\"\n        G1 X{n + 1}",
            6,
            "string",
        ),
        (
            "let-template-unknown-name",
            "        LET s=\"a {P} {nope}\"",
            5,
            "unknown name `nope`",
        ),
        (
            "let-template-bad-escape",
            "        LET s=\"a \\\\q {P}\"",
            5,
            "unknown escape",
        ),
    ];
    for (name, b, line, msg) in cases {
        let extra = format!("{}gcode-macro \"MM\" {{\n    gcode \"G28\"\n}}\n", body(b));
        let e = error(name, &extra);
        assert_eq!(e.0, "top.kdl", "{name}: {e:?}");
        assert_eq!(e.1, *line, "{name}: {e:?}");
        assert!(e.3.contains(msg), "{name}: {e:?}");
    }
    // A column points into the expression.
    let e = error("column", &body("        G1 X{1 + foo}"));
    assert_eq!((e.1, e.2), (5, 18), "{e:?}");
    // A computed line's argument error points past its word, not at the
    // line start (review of ksk-pk44, 8).
    let e = error("computed-column", &body("        {\"MM\"} T = 1"));
    assert_eq!((e.1, e.2), (5, 15), "{e:?}");
}

/// Quoted values are strings everywhere: a body call giving one to a
/// number or bool parameter is a load error; string defaults are
/// templates (untrimmed); a number default mixing text is refused.
#[test]
fn quoted_values_are_strings() {
    let callee = "gcode-macro \"S\" {\n    param \"N\" type=\"number\" default=1\n    param \"B\" type=\"bool\" default=#false\n    gcode \"ECHO {N}\"\n}\n";
    for (name, call) in [
        ("q-num", "S N=\\\"5\\\""),
        ("q-num-expr", "S N=\\\"{1}\\\""),
        ("q-bool", "S B=\\\"true\\\""),
    ] {
        let extra = format!("{callee}gcode-macro \"C\" {{\n    gcode \"{call}\"\n}}\n");
        let (_, line, _, msg) = error(name, &extra);
        assert_eq!(line, 9, "{name}");
        assert!(msg.contains("a quoted value is a string"), "{name}: {msg}");
        // The example is the user's own value when it is one of the type.
        let want = match name {
            "q-num" => "write it without quotes (`N=5`)",
            "q-bool" => "write it without quotes (`B=true`)",
            _ => "write the number without quotes",
        };
        assert!(msg.contains(want), "{name}: {msg}");
    }
    let ok = format!("{callee}gcode-macro \"C\" {{\n    gcode \"S N={{1}} B=true\"\n}}\n");
    load("q-ok", &ok, &[]).unwrap();
    let (_, _, _, msg) = error(
        "num-default-mixed",
        "gcode-macro \"D\" {\n    param \"N\" type=\"number\" default=\"1{2}\"\n    gcode \"ECHO {N}\"\n}\n",
    );
    assert!(msg.contains("text with expressions is a string"), "{msg}");
    let c = load(
        "str-defaults",
        "gcode-macro \"D\" {\n    param \"A\" type=\"string\" default=\" {{ \"\n    param \"B\" type=\"string\" default=\" a \"\n    param \"C\" type=\"string\" default=\"x{1 + 1}{{y}}\"\n    param \"E\" type=\"string\" default=\"{1 + 1}\"\n    gcode \"ECHO {A}\"\n}\n",
        &[],
    )
    .unwrap();
    let d = c.macros.get("D").unwrap();
    let texts: Vec<_> = d
        .params
        .iter()
        .map(|p| p.default_text.clone().unwrap())
        .collect();
    assert_eq!(texts, [" { ", " a ", "x{1 + 1}{{y}}", "{1 + 1}"]);
    // Defaults are evaluated by the run; the trimmed-brace one is text.
    assert_eq!(
        d.params[0].default,
        Some(kiseki_config::macros::Expr::Const(
            kiseki_config::macros::Value::Str(" { ".into())
        ))
    );
}

/// Classic or computed is decided on the command word after comments
/// and a line number (review of ksk-pk44, 2, 4 and 5).
#[test]
fn classic_or_computed_word() {
    let c = load(
        "classic-computed",
        "gcode-macro \"K\" {\n    gcode \"\"\"\n        LET n=90\n        G{n};c\n        G{n}(c)\n        G{n} ;c\n        N10 {\"KTWO\"} T=1\n        ECHO{n} a=\"b;c\n        \"\"\"\n}\ngcode-macro \"KTWO\" {\n    param \"T\" type=\"number\"\n    gcode \"ECHO {T}\"\n}\n",
        &[],
    )
    .unwrap();
    let k = c.macros.get("K").unwrap();
    for i in 1..=3 {
        assert!(
            matches!(k.steps[i].kind, StepKind::Command(_)),
            "{i}: {:?}",
            k.steps[i].kind
        );
    }
    let StepKind::Call(CallStep {
        word: WordT::Computed { word: t, .. },
        args,
    }) = &k.steps[4].kind
    else {
        panic!("{:?}", k.steps[4].kind)
    };
    // The line number is dropped: the word is the expression alone.
    assert!(
        matches!(t.0.as_slice(), [kiseki_config::macros::Part::Expr(_)]),
        "{t:?}"
    );
    assert_eq!(args.len(), 1);
    assert!(
        matches!(k.steps[5].kind, StepKind::Echo(_)),
        "{:?}",
        k.steps[5].kind
    );
}

#[test]
fn duplicate_keys_and_console_word_names() {
    let extra = r#"
gcode-macro "S" {
    param "N" type="number" default=1
    gcode "ECHO {N}"
}
gcode-macro "C" {
    gcode "S n=2 N=3"
}
"#;
    let (_, line, _, msg) = error("dup-key", extra);
    assert_eq!(line, 9);
    assert!(msg.contains("N is given twice"), "{msg}");
    // At run time (a console call) too.
    let c = load("dup-ok", "gcode-macro \"S\" {\n    param \"N\" type=\"number\" default=1\n    gcode \"ECHO {N}\"\n}\n", &[]).unwrap();
    let s = c.macros.get("S").unwrap();
    let e = s
        .bind(&args("n=2 N=3").unwrap(), |_| unreachable!())
        .unwrap_err();
    assert!(e.contains("N is given twice"), "{e}");
    // A macro named like a console command loads, with a warning.
    let c = load(
        "console-word",
        "gcode-macro \"PAUSE\" {\n    gcode \"M105\"\n}\n",
        &[],
    )
    .unwrap();
    assert!(
        c.warnings
            .iter()
            .any(|w| w.message.contains("`pause` is also a ks console command")),
        "{:?}",
        c.warnings
    );
}

#[test]
fn definitely_set_locals_load() {
    // Set on every path: both branches, before a loop, earlier in one LET,
    // or before an ABORT-ending branch.
    let c = load(
        "definite",
        r#"
gcode-macro "M" {
    param "P" type="number" default=1
    gcode """
        IF {P > 0}
          LET a=1
        ELSEIF {P < -1}
          LET a=2
        ELSE
          LET a=3
        END
        LET n=0 m={n + 1}
        WHILE {n < 3}
          LET n={n + 1} k={a}
          G1 X{k}
        END
        IF {P > 100}
          ABORT too big
        ELSE
          LET b=1
        END
        ECHO {a + m + b}
        """
}
"#,
        &[],
    );
    assert!(c.is_ok(), "{:?}", c.err().map(|e| e.to_string()));
}

#[test]
fn names_and_calls() {
    let e = error(
        "builtin",
        "gcode-macro \"SET_FAN_SPEED\" {\n    gcode \"G28\"\n}\n",
    );
    assert!(e.3.contains("built-in"), "{e:?}");
    // The heater builtins are reserved too (ksk-3wzc): a config macro of
    // that name is a load error, not a wrapper.
    for name in [
        "SET_HEATER_TEMPERATURE",
        "TEMPERATURE_WAIT",
        "TURN_OFF_HEATERS",
    ] {
        let e = error(
            &format!("builtin-{name}"),
            &format!("gcode-macro \"{name}\" {{\n    gcode \"G28\"\n}}\n"),
        );
        assert!(e.3.contains("built-in"), "{name}: {e:?}");
    }
    let e = error("control", "gcode-macro \"WHILE\" {\n    gcode \"G28\"\n}\n");
    assert!(e.3.contains("control word"), "{e:?}");
    let e = error("g-form", "gcode-macro \"G29\" {\n    gcode \"G28\"\n}\n");
    assert!(e.3.contains("invalid macro name"), "{e:?}");
    let e = error(
        "lower",
        "gcode-macro \"pa_tower\" {\n    gcode \"G28\"\n}\n",
    );
    assert!(e.3.contains("invalid macro name"), "{e:?}");
    // Same name as another named node: one namespace.
    let e = error(
        "recursion",
        "gcode-macro \"A\" {\n    gcode \"B\"\n}\ngcode-macro \"B\" {\n    gcode \"A\"\n}\n",
    );
    assert!(e.3.contains("calls itself"), "{e:?}");
    let e = error("self", "gcode-macro \"A\" {\n    gcode \"A\"\n}\n");
    assert!(e.3.contains("A -> A"), "{e:?}");
    let e = error(
        "required",
        "gcode-macro \"A\" {\n    param \"N\" type=\"number\"\n    gcode \"G28\"\n}\ngcode-macro \"B\" {\n    gcode \"A\"\n}\n",
    );
    assert!(e.3.contains("N is required"), "{e:?}");
    // A harmless extended name may be a body line or a macro.
    load(
        "harmless",
        "gcode-macro \"SET_PRINT_STATS_INFO\" {\n    gcode \"M117 hi\"\n}\n",
        &[],
    )
    .unwrap();
    load(
        "harmless-line",
        "gcode-macro \"B\" {\n    gcode \"SET_PRINT_STATS_INFO\"\n}\n",
        &[],
    )
    .unwrap();
    // The object labels are built-in commands (exclude object, user
    // decision 2026-12-06): a macro may not take their names.
    for n in [
        "EXCLUDE_OBJECT_DEFINE",
        "EXCLUDE_OBJECT_START",
        "EXCLUDE_OBJECT_END",
        "EXCLUDE_OBJECT",
    ] {
        let e = error(
            &format!("builtin-{n}"),
            &format!("gcode-macro \"{n}\" {{\n    gcode \"M117 hi\"\n}}\n"),
        );
        assert!(e.3.contains("has the name of a built-in command"), "{e:?}");
    }
}

#[test]
fn param_declarations() {
    let e = error(
        "ptype",
        "gcode-macro \"A\" {\n    param \"N\" type=\"int\"\n    gcode \"G28\"\n}\n",
    );
    assert!(e.3.contains("int"), "{e:?}");
    let e = error(
        "pdefault",
        "gcode-macro \"A\" {\n    param \"N\" type=\"number\" default=#true\n    gcode \"G28\"\n}\n",
    );
    assert!(e.3.contains("is not a number"), "{e:?}");
    let e = error(
        "prange",
        "gcode-macro \"A\" {\n    param \"N\" type=\"number\" default=5 max=1\n    gcode \"G28\"\n}\n",
    );
    assert!(e.3.contains("outside min/max"), "{e:?}");
    let e = error(
        "plower",
        "gcode-macro \"A\" {\n    param \"n\" type=\"number\"\n    gcode \"G28\"\n}\n",
    );
    assert!(e.3.contains("upper case"), "{e:?}");
    let e = error(
        "pexpr",
        "gcode-macro \"A\" {\n    param \"N\" type=\"number\" default=\"{N + 1}\"\n    gcode \"G28\"\n}\n",
    );
    assert_eq!(e.1, 4, "{e:?}");
    assert!(e.3.contains("unknown name `N`"), "{e:?}");
    let e = error("nobody", "gcode-macro \"A\" {\n    description \"x\"\n}\n");
    assert!(e.3.contains("gcode"), "{e:?}");
}

/// `min`/`max` as an expression over what the config fixes: numbers once
/// the config is loaded, checked like written ones.
#[test]
fn param_bounds_from_the_config() {
    let node = |p: &str| {
        format!(
            "gcode-macro \"A\" {{\n    param \"N\" type=\"number\" {p}\n    gcode \"G28\"\n}}\n"
        )
    };
    let hot = "min=\"{printer.heaters.hotend.min_extrude_temp}\" max=\" {printer.heaters.hotend.max_target - 10} \"";
    let c = load("bound-ok", &node(hot), &[]).unwrap_or_else(|e| panic!("{e}"));
    let m = c.macros.get("A").unwrap();
    let text = |n: Option<macros::Num>| n.map(|n| n.text());
    assert_eq!(text(m.params[0].min).as_deref(), Some("170"));
    assert_eq!(text(m.params[0].max).as_deref(), Some("250"));
    let bind = |l: &str| m.bind(&args(l).unwrap(), |_| Err("no default".into()));
    assert!(bind("N=170").is_ok());
    assert!(bind("N=250").is_ok());
    assert!(bind("N=169").unwrap_err().contains("below its minimum 170"));
    assert!(bind("N=251").unwrap_err().contains("above its maximum 250"));

    for (i, b) in [
        "{printer.config.axes.z.max}",
        "{printer.config.kinematics.max_velocity}",
        "{printer.toolhead.nozzle_diameter * 2}",
        "{printer.toolheads.t0.filament_diameter}",
    ]
    .iter()
    .enumerate()
    {
        let c = load(
            &format!("bound-ok-{i}"),
            &node(&format!("max=\"{b}\"")),
            &[],
        )
        .unwrap_or_else(|e| panic!("{b}: {e}"));
        assert!(c.macros.get("A").unwrap().params[0].max.is_some(), "{b}");
    }

    // A literal in another macro's call is checked at load.
    let e = error(
        "bound-call",
        &format!(
            "{}gcode-macro \"B\" {{\n    gcode \"A N=999\"\n}}\n",
            node(hot)
        ),
    );
    assert!(e.3.contains("above its maximum 250"), "{e:?}");

    for (i, (p, want)) in [
        // Not fixed by the config, or no value in it.
        (
            "max=\"{printer.heaters.hotend.temp}\"",
            "the config does not fix `printer.heaters.hotend.temp`",
        ),
        (
            "min=\"{printer.heaters.bed.min_extrude_temp}\"",
            "`printer.heaters.bed.min_extrude_temp` has no value: no extruder uses this heater",
        ),
        (
            "max=\"{printer.heaters.nope.max_target}\"",
            "no heater named `nope`",
        ),
        ("max=\"{N}\"", "unknown name `N`"),
        ("max=\"{1 / 0}\"", "max of N"),
        ("max=\"{true}\"", "a bool, not a number"),
        ("max=\"250\"", "a number or one whole"),
        ("max=\"{1}0\"", "a number or one whole"),
        // The checks of written bounds hold for evaluated ones.
        (
            "min=300 max=\"{printer.heaters.hotend.max_target}\"",
            "min 300 is above max 260",
        ),
        (
            "default=300 max=\"{printer.heaters.hotend.max_target}\"",
            "outside min/max",
        ),
    ]
    .iter()
    .enumerate()
    {
        let e = error(&format!("bound-bad-{i}"), &node(p));
        assert_eq!((e.0.as_str(), e.1), ("top.kdl", 4), "{p}: {e:?}");
        assert!(e.3.contains(want), "{p}: want `{want}` in {e:?}");
    }
    let e = error(
        "bound-bool",
        "gcode-macro \"A\" {\n    param \"N\" type=\"bool\" max=\"{1}\"\n    gcode \"G28\"\n}\n",
    );
    assert!(e.3.contains("is for number parameters"), "{e:?}");
}

/// A bad parameter that `{args}` takes from the overridden macro is
/// reported once, where it is declared.
#[test]
fn a_bad_param_of_an_overridden_macro_is_reported_once() {
    for (i, p) in [
        "min=5 max=1",
        "default=5 max=1",
        "max=\"{printer.heaters.hotend.temp}\"",
        "default=\"{nope}\"",
    ]
    .iter()
    .enumerate()
    {
        let e = load(
            &format!("bound-once-{i}"),
            &format!(
                "gcode-macro \"A\" {{\n    param \"N\" type=\"number\" {p}\n    gcode \"G28\"\n}}\ngcode-macro \"A\" rename-previous=\"A_BASE\" {{\n    gcode \"A_BASE {{args}}\"\n}}\n"
            ),
            &[],
        )
        .unwrap_err();
        assert_eq!(e.0.len(), 1, "{p}: {e}");
    }
}

/// The shipped Ender configs load.
#[test]
fn the_shipped_configs_load() {
    for f in [
        "ender3-skr-mini-eddy.kdl",
        "ender3-skr-mini-test-fixture.kdl",
    ] {
        PrinterConfig::load(
            root().join("configs/printers").join(f),
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards")],
                ..Default::default()
            },
        )
        .unwrap_or_else(|e| panic!("{f}: {e}"));
    }
}

/// `visible` and `group` are checked like any property; the node name is
/// the one constant.
#[test]
fn front_end_hints_are_checked() {
    let e = error(
        "vis",
        "gcode-macro \"A\" visible=1 {\n    gcode \"G28\"\n}\n",
    );
    assert_eq!(e.1, 3, "{e:?}");
    let e = error(
        "grp",
        "gcode-macro \"A\" group=\"\" {\n    gcode \"G28\"\n}\n",
    );
    assert!(e.3.contains("non-empty string"), "{e:?}");
    let e = error(
        "grp2",
        "gcode-macro \"A\" group=#true {\n    gcode \"G28\"\n}\n",
    );
    assert!(e.3.contains("non-empty string"), "{e:?}");
    assert_eq!(macros::NODE, "gcode-macro");
    let e = error("old", "macro \"A\" {\n    gcode \"G28\"\n}\n");
    assert!(e.3.contains("gcode-macro"), "{e:?}");
}

#[test]
fn quoted_values_in_bodies() {
    // A `;`, `(` and `*` inside a quoted value are text; braces inside
    // quotes are expressions (escaped when rendered); an expression's
    // string literal takes `\"`.
    let c = load(
        "quoted",
        r##"
gcode-macro "SAY" {
    param "T" type="string" default=""
    gcode "ECHO {T}"
}
gcode-macro "OUTER" {
    param "MSG" type="string" default="a \"b\""
    gcode #"""
        SAY T="x ; y ( z * {MSG}" ; a real comment
        SAY T={"x\"y"}
        LET s="q\\r"
        SET_PRESSURE_ADVANCE ADVANCE=0.1 ; (not quoted) "
        M117 5" nozzle ; a G-code line with a stray quote
        """#
}
"##,
        &[],
    )
    .unwrap();
    let m = c.macros.get("OUTER").unwrap();
    let StepKind::Call(CallStep {
        word: WordT::Named(n),
        args,
    }) = &m.steps[0].kind
    else {
        panic!("{:?}", m.steps[0].kind)
    };
    assert_eq!(n, "SAY");
    // One quoted value: a template of the text and `{MSG}`.
    assert!(
        matches!(args.as_slice(), [a] if matches!(a.value, ValueT::Quoted(kiseki_config::macros::Expr::Concat(_)))),
        "{args:?}"
    );
    let StepKind::Call(CallStep { args, .. }) = &m.steps[1].kind else {
        panic!()
    };
    assert!(matches!(args[0].value, ValueT::Expr(_)), "{args:?}");
    let StepKind::Let(sets) = &m.steps[2].kind else {
        panic!()
    };
    assert_eq!(
        sets[0].1,
        kiseki_config::macros::Expr::Const(Value::Str("q\\r".into()))
    );
}

#[test]
fn quote_load_errors() {
    let body = |b: &str| {
        format!(
            "gcode-macro \"SAY\" {{\n    param \"T\" type=\"string\" default=\"\"\n    gcode \"ECHO {{T}}\"\n}}\ngcode-macro \"M\" {{\n    gcode #\"\"\"\n{b}\n\"\"\"#\n}}\n"
        )
    };
    let (_, _, _, m) = error("unterminated", &body(r#"SAY T="open ; x"#));
    assert!(m.contains("unterminated"), "{m}");
    let (_, _, _, m) = error("bad-escape", &body(r#"SAY T="a\n""#));
    assert!(m.contains("unknown escape"), "{m}");
    let (_, _, _, m) = error("star", &body(r#"SET_FAN_SPEED FAN="a*" SPEED=1*3"#));
    assert!(m.contains("checksum"), "{m}");
    let (_, _, _, m) = error("expr-escape", &body(r#"SAY T={"a\q"}"#));
    assert!(m.contains("unknown escape"), "{m}");
    // A computed command word: a macro-syntax line at load.
    let (_, _, _, m) = error("computed-open", &body(r#"{"SAY"} T="a;b"#));
    assert!(m.contains("unterminated"), "{m}");
    let (_, _, _, m) = error("computed-escape", &body(r#"{"SAY"} T="a\q""#));
    assert!(m.contains("unknown escape"), "{m}");
    let (_, _, _, m) = error("computed-space", &body(r#"{"SAY"} T= "a""#));
    assert!(m.contains("no spaces around"), "{m}");
    let (_, _, _, m) = error("computed-star", &body(r#"{"SAY"} T=1*2"#));
    assert!(m.contains("checksum"), "{m}");
    let (_, _, _, m) = error("quoted-close", &body(r#"SAY T="a}b""#));
    assert!(m.contains("write `}}`"), "{m}");
    // A computed word is letters, digits, `_` and expressions, as when it
    // runs (review of ksk-cf0f, 8).
    for (n, w) in [
        ("star", "{\"SAY\"}*"),
        ("eq", "{\"SAY\"}=1"),
        ("quote", "{\"SAY\"}\"x"),
    ] {
        let (_, l, c, m) = error(&format!("computed-word-{n}"), &body(w));
        assert!(m.contains("a computed command word is letters"), "{n}: {m}");
        assert_eq!((l, c), (9, 8), "{n}");
    }
    // A macro or a built-in takes `KEY=VALUE` only: a bare word is a load
    // error at the word; a computed line may hold bare words, also with
    // expressions (review of ksk-cf0f, 3).
    let (_, _, c, m) = error("bare-macro", &body("SAY T=1 {\"x\"}"));
    assert!(m.contains("SAY: `{\"x\"}` is not KEY=VALUE"), "{m}");
    assert_eq!(c, 9);
    let (_, _, _, m) = error("bare-extended", &body("SET_FAN_SPEED junk"));
    assert!(m.contains("SET_FAN_SPEED: `junk` is not KEY=VALUE"), "{m}");
    load(
        "bare-computed",
        &body("LET c=\"ECHO\" x=\"w\"\n{c} hello {x} X{1 + 1}\nSET_PRINT_STATS_INFO {x}"),
        &[],
    )
    .unwrap();
}

/// A `( ... )` comment before the command word is skipped, for every kind
/// of word (review of ksk-cf0f, 1).
#[test]
fn leading_comments_before_the_word() {
    let c = load(
        "leading-comments",
        "gcode-macro \"SAY\" {\n    param \"T\" type=\"string\" default=\"\"\n    gcode \"ECHO {T}\"\n}\ngcode-macro \"K\" {\n    gcode #\"\"\"\n(a) SAY T=1\nN5 (b)(c) SET_FAN_SPEED FAN=part SPEED=1\n(d) {\"SAY\"} T=2\n(e) IF {true}\n(f) ECHO x\n(g) END\n(h) G1 X1\n(i) LET v=1\n\"\"\"#\n}\n",
        &[],
    )
    .unwrap();
    let k = c.macros.get("K").unwrap();
    let kinds: Vec<&StepKind> = k.steps.iter().map(|s| &s.kind).collect();
    assert!(
        matches!(kinds[0], StepKind::Call(CallStep { word: WordT::Named(n), .. }) if n == "SAY"),
        "{kinds:?}"
    );
    assert!(
        matches!(kinds[1], StepKind::Call(CallStep { word: WordT::Named(n), .. }) if n == "SET_FAN_SPEED"),
        "{kinds:?}"
    );
    assert!(matches!(
        kinds[2],
        StepKind::Call(CallStep {
            word: WordT::Computed { .. },
            ..
        })
    ));
    assert!(matches!(kinds[3], StepKind::If { .. }), "{kinds:?}");
    assert!(matches!(kinds[4], StepKind::Echo(_)), "{kinds:?}");
    assert!(matches!(kinds[5], StepKind::Command(_)), "{kinds:?}");
    assert!(matches!(kinds[6], StepKind::Let(_)), "{kinds:?}");
    // And on a run-time line.
    assert!(calls(&c, "(note) SAY T=1"));
    assert!(calls(&c, "N3 (a) (b) say"));
}

#[test]
fn brace_escapes() {
    let c = load(
        "braces",
        r##"
gcode-macro "SAY" {
    param "T" type="string" default="{{x}}"
    param "U" type="string" default="{\"{\"}"
    gcode "ECHO {T}"
}
gcode-macro "OUTER" {
    gcode #"""
        SAY T="a{{b}}"
        LET s="a }} b"
        ECHO {{x}} {"}"}
        M117 {{
        {"SAY"} T="a;b (c"
        G{1} X1
        """#
}
"##,
        &[],
    )
    .unwrap();
    let say = c.macros.get("SAY").unwrap();
    assert_eq!(say.params[0].default_text.as_deref(), Some("{x}"));
    assert_eq!(
        say.params[0].default,
        Some(kiseki_config::macros::Expr::Const(Value::Str("{x}".into())))
    );
    assert!(matches!(
        say.params[1].default,
        Some(kiseki_config::macros::Expr::Const(Value::Str(ref s))) if s == "{"
    ));
    let m = c.macros.get("OUTER").unwrap();
    use kiseki_config::macros::Part;
    let StepKind::Call(CallStep { args, .. }) = &m.steps[0].kind else {
        panic!()
    };
    assert_eq!(
        args[0].value,
        ValueT::Quoted(kiseki_config::macros::Expr::Const(Value::Str(
            "a{b}".into()
        )))
    );
    let StepKind::Let(sets) = &m.steps[1].kind else {
        panic!()
    };
    assert_eq!(
        sets[0].1,
        kiseki_config::macros::Expr::Const(Value::Str("a } b".into()))
    );
    let StepKind::Echo(t) = &m.steps[2].kind else {
        panic!()
    };
    assert_eq!(t.0[0], Part::Text("{x} ".into()));
    let StepKind::Command(t) = &m.steps[3].kind else {
        panic!()
    };
    assert_eq!(t.0, vec![Part::Text("M117 {".into())]);
    let StepKind::Call(CallStep {
        word: WordT::Computed { .. },
        args,
    }) = &m.steps[4].kind
    else {
        panic!("{:?}", m.steps[4].kind)
    };
    assert_eq!(
        args[0].value,
        ValueT::Quoted(kiseki_config::macros::Expr::Const(Value::Str(
            "a;b (c".into()
        )))
    );
    assert!(matches!(m.steps[5].kind, StepKind::Command(_)));
}

#[test]
fn param_required_and_description() {
    let c = load(
        "required",
        r#"
gcode-macro "P" {
    param "A" type="number" required=#true description="The first"
    param "B" type="number" default=1 required=#false
    gcode "G4 P{A + B}"
}
"#,
        &[],
    )
    .unwrap();
    let m = c.macros.get("P").unwrap();
    assert!(m.params[0].required());
    assert_eq!(m.params[0].description.as_deref(), Some("The first"));
    assert!(!m.params[1].required());
    assert!(
        m.bind(&args("B=2").unwrap(), |_| unreachable!())
            .unwrap_err()
            .contains("A is required")
    );
    for (t, p, want) in [
        (
            "req-default",
            r#"type="number" default=1 required=#true"#,
            "contradict",
        ),
        (
            "notreq-nodefault",
            r#"type="number" required=#false"#,
            "needs a `default`",
        ),
        ("req-type", r#"type="number" required="yes""#, ""),
        (
            "desc-type",
            r#"type="number" default=1 description=5"#,
            "description",
        ),
    ] {
        let (_, _, _, m) = error(
            t,
            &format!("gcode-macro \"P\" {{\n    param \"A\" {p}\n    gcode \"G4\"\n}}\n"),
        );
        assert!(m.contains(want), "{t}: {m}");
    }
}

struct StrEnv(&'static str);
impl macros::Env for StrEnv {
    fn param(&self, _: usize) -> Value {
        Value::Str(self.0.into())
    }
    fn local(&self, _: usize) -> Option<Value> {
        None
    }
    fn state(&self, _: &macros::StateRef) -> Result<Value, String> {
        Err("none".into())
    }
}

/// A value substituted inside a quoted value of a computed line's text has
/// `"` and `\` escaped; outside quotes it is inserted as it is (review of
/// ksk-cf0f, minor 1).
#[test]
fn computed_line_text_escapes_values_in_quotes() {
    let c = load(
        "quoted-subst",
        "gcode-macro \"Q\" {\n    param \"V\" type=\"string\"\n    gcode \"\"\"\n        LET c=\"ECHO\"\n        {c} T=\"{V}\" U={V}\n        \"\"\"\n}\n",
        &[],
    )
    .unwrap();
    let m = c.macros.get("Q").unwrap();
    let StepKind::Call(CallStep {
        word: WordT::Computed { text, .. },
        ..
    }) = &m.steps[1].kind
    else {
        panic!("{:?}", m.steps[1].kind)
    };
    let s = text.render(&StrEnv("q\"q\\r")).unwrap();
    assert_eq!(s, "T=\"q\\\"q\\\\r\" U=q\"q\\r");
}

/// Every leaf of every object of the config's model is a macro name with
/// the schema's type, `printer.toolheads.t0.*` beside `printer.toolhead.*`;
/// a name that is no schema path is a load error saying what exists.
#[test]
fn every_object_leaf_is_a_macro_name_of_the_schemas_type() {
    let base = load("om1b-base", "", &[]).unwrap();
    let ids = macros::object_ids(&base);
    for want in [
        "toolhead",
        "toolheads.t0",
        "probes.eddy",
        "calibration.eddy",
    ] {
        assert!(ids.iter().any(|(i, _)| i == want), "{want}: {ids:?}");
    }
    let mut lines = String::new();
    let mut names = Vec::new();
    for (id, kind) in &ids {
        let schema = kiseki_api::objects::kind_schema(*kind);
        for leaf in macros::macro_leaves(*kind) {
            let f = schema.fields.iter().find(|f| f.path == leaf).unwrap();
            let ty = macros::leaf_type(&f.ty).unwrap();
            let n = format!("printer.{id}.{leaf}");
            // A segment that is not an identifier is written `["..."]`.
            let written: String = format!("{id}.{leaf}")
                .split('.')
                .map(|seg| {
                    if seg.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                        format!(".{seg}")
                    } else {
                        format!("[\"{seg}\"]")
                    }
                })
                .collect();
            let i = names.len();
            // `w` type-checks only with the name's type.
            let use_ = match ty {
                Type::Number => format!("v{i} + 1"),
                Type::Bool => format!("not v{i}"),
                Type::Str => format!("v{i} == printer.job.state"),
            };
            lines += &format!("LET v{i}={{printer{written}}} w{i}={{{use_}}}\n");
            names.push(n);
        }
    }
    assert!(names.len() > 150, "{}", names.len());
    let c = load(
        "om1b-all",
        &format!("gcode-macro \"ALL\" {{\n    gcode #\"\"\"\n{lines}\"\"\"#\n}}\n"),
        &[],
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let m = c.macros.get("ALL").unwrap();
    for (step, n) in m.steps.iter().zip(&names) {
        let StepKind::Let(l) = &step.kind else {
            panic!("{n}: not a LET")
        };
        match &l[0].1 {
            macros::Expr::State(r) => assert_eq!(r.name(), *n),
            // What the config fixes is folded at load.
            macros::Expr::Const(_) => assert!(
                n.starts_with("printer.config.axes.")
                    || n.starts_with("printer.config.kinematics.")
                    || n.ends_with(".max_target")
                    || n.ends_with(".min_extrude_temp")
                    || n.ends_with(".nozzle_diameter")
                    || n.ends_with(".filament_diameter"),
                "{n}"
            ),
            e => panic!("{n}: {e:?}"),
        }
    }
    // An extension's value is resolved at evaluation: a string at load.
    load(
        "om1b-ext",
        "gcode-macro \"E\" {\n    gcode \"LET v={printer.ext.timelapse.frames} w={v == printer.job.state}\"\n}\n",
        &[],
    )
    .unwrap_or_else(|e| panic!("{e}"));
}

#[test]
fn names_outside_the_schema_are_load_errors_saying_what_exists() {
    let cases: &[(&str, &[&str])] = &[
        // Unknown object: the objects are listed.
        (
            "printer.heatr.bed.temp",
            &[
                "unknown printer name `printer.heatr.bed.temp`",
                "heaters.<name>",
                "toolhead",
                "`ks model list` or the API's `objects.list` lists them",
            ],
        ),
        // Unknown field: the kind's leaves, with a guess.
        (
            "printer.heaters.bed.tmp",
            &[
                "heater `heaters.bed` has no field `tmp`",
                "did you mean `temp`",
                "max_target",
                "`ks model get heaters.bed` or the API's `objects.schema` shows them",
            ],
        ),
        // Unknown collection member.
        ("printer.fans.nope.duty", &["no fan named `nope` (fans: "]),
        (
            "printer.toolheads.t1.homed.x",
            &["no toolhead named `t1` (toolheads: t0)"],
        ),
        (
            "printer.heaters",
            &["is a collection; name one of its heaters"],
        ),
        // An object, a structure, an array.
        (
            "printer.toolhead",
            &[
                "`toolhead` is an object; read one of its fields",
                "live_position.x",
            ],
        ),
        (
            "printer.toolhead.homed",
            &["is a structure; read one of its members (x, y, z)"],
        ),
        (
            "printer.config.errors",
            &["is an array, not a value a macro can read"],
        ),
        (
            "printer.ext.timelapse",
            &["`printer.ext.<extension>.<key>`"],
        ),
        ("printer.sim.toolhead.w", &["has no field `toolhead.w`"]),
        // Old names still name the new one, also under a valid object.
        (
            "printer.toolhead.velocity",
            &["`printer.toolhead.velocity` is now `printer.motion.velocity`"],
        ),
    ];
    for (i, (n, wants)) in cases.iter().enumerate() {
        let e = error(
            &format!("om1b-err-{i}"),
            &format!("gcode-macro \"M\" {{\n    gcode \"ECHO {{{n}}}\"\n}}\n"),
        );
        assert_eq!((e.0.as_str(), e.1), ("top.kdl", 4), "{n}: {e:?}");
        for w in *wants {
            assert!(e.3.contains(w), "{n}: want `{w}` in {}", e.3);
        }
    }
}

/// A one-line `gcode "..."` body reports its errors on its own line, at
/// the column in the string (K-760); a multi-line string's body starts on
/// the next line.
#[test]
fn a_one_line_body_reports_its_own_line_and_column() {
    let (f, l, c, m) = error(
        "one-line",
        "gcode-macro \"GO\" {\n    gcode \"FOO_BAR X=1\"\n}\n",
    );
    assert!(m.contains("unknown command `FOO_BAR`"), "{m}");
    assert_eq!((f.as_str(), l, c), ("top.kdl", 4, 12));
    let (_, l, c, _) = error(
        "one-line-raw",
        "gcode-macro \"GO\" {\n    gcode #\"FOO_BAR X=1\"#\n}\n",
    );
    assert_eq!((l, c), (4, 13));
    let (_, l, c, _) = error(
        "multi-line",
        "gcode-macro \"GO\" {\n    gcode \"\"\"\n      G28\n      FOO_BAR X=1\n      \"\"\"\n}\n",
    );
    assert_eq!((l, c), (6, 7));
    // An escaped newline: every body line is on the `gcode` line, found
    // after the opening quote and the line before it (quickfix review
    // findings 3 and 4); the same text later in the file does not count.
    let (_, l, c, m) = error(
        "one-line-escaped-newline",
        "gcode-macro \"GO\" {\n    gcode \"G28\\nFOO_BAR X=1\"\n}\n// FOO_BAR X=1 here\n",
    );
    assert!(m.contains("unknown command `FOO_BAR`"), "{m}");
    assert_eq!((l, c), (4, 17));
    // Body text that also occurs before the string (`code` in `gcode`).
    let (_, l, c, _) = error(
        "one-line-text-before",
        "gcode-macro \"GO\" {\n    gcode \"code\"\n}\n",
    );
    assert_eq!((l, c), (4, 12));
}

fn mac(name: &str, body: &str) -> String {
    format!("gcode-macro \"{name}\" {{\n    gcode #\"\"\"\n{body}\n        \"\"\"#\n}}\n")
}

/// A toolhead's name is a macro value; toolhead 0 is an object on every
/// printer, but a config that declares no toolhead with tool 0 has no name
/// for it, which is a load error, as is a toolhead number no toolhead has.
#[test]
fn a_toolheads_name_needs_that_toolhead() {
    let renamed = "remove toolhead \"t0\"\n\
        toolhead \"left\" tool=2 { heater \"hotend\"; part-fan \"part\"; extruder { stepper \"extruder\"; } }\n";
    let ok = |test: &str, extra: &str| {
        load(test, extra, &[]).unwrap_or_else(|e| panic!("{e}"));
    };
    ok(
        "th-name-0",
        &mac(
            "N",
            "        ECHO {printer.toolheads.t0.name} {printer.toolhead.name}",
        ),
    );
    ok(
        "th-name-2",
        &format!(
            "{renamed}{}",
            mac(
                "N",
                "        ECHO {printer.toolheads.t2.name} {printer.toolhead.name} {printer.toolheads.t2.homed.xy}"
            )
        ),
    );
    let (_, _, _, e) = error(
        "th-name-no0",
        &format!(
            "{renamed}{}",
            mac("N", "        ECHO {printer.toolheads.t0.name}")
        ),
    );
    assert!(
        e.contains("`printer.toolheads.t0.name`: this config declares no toolhead with tool 0"),
        "{e}"
    );
    let (_, _, _, e) = error(
        "th-name-1",
        &mac("N", "        ECHO {printer.toolheads.t1.name}"),
    );
    assert!(e.contains("toolheads.t1"), "{e}");
    let (_, _, _, e) = error(
        "th-homed-1",
        &mac("N", "        ECHO {printer.toolheads.t1.homed.all}"),
    );
    assert!(e.contains("toolheads.t1"), "{e}");
}

/// The text of a step that is a classic line without expressions.
fn command(c: &PrinterConfig, mac: &str) -> String {
    match &c.macros.get(mac).unwrap().steps[0].kind {
        StepKind::Command(t) => format!("{:?}", t.0),
        k => panic!("{k:?}"),
    }
}

/// A repeated `gcode-macro` replaces the earlier one whole, never merges.
#[test]
fn a_repeated_macro_replaces_the_earlier_one() {
    let first = r#"gcode-macro "A" group="g" { description "one"; param "X" type="number"; gcode "G4 P1" }"#;
    let second = r#"gcode-macro "A" { gcode "G4 P2" }"#;
    let inc = [("one.kdl", &*format!("format-version 1\n{first}"))];
    for (t, extra, files) in [
        ("again-same", format!("{first}\n{second}"), &[][..]),
        (
            "again-include",
            format!("include \"one.kdl\"\n{second}"),
            &inc[..],
        ),
    ] {
        let c = load(t, &extra, files).unwrap();
        let a = c.macros.get("A").unwrap();
        assert_eq!((a.description.as_str(), a.params.len()), ("", 0));
        assert_eq!(a.group, None);
        assert!(command(&c, "A").contains("G4 P2"));
    }
    // Nothing of the first is left to fill the second in.
    let (.., m) = error(
        "again-part",
        &format!("{first}\ngcode-macro \"A\" {{ description \"two\" }}"),
    );
    assert!(m.contains("gcode"), "{m}");
}

#[test]
fn rename_previous_overrides_a_macro() {
    let inc = r#"format-version 1
gcode-macro "A" group="g" {
    param "X" type="number" min=0
    param "Y" type="number" default=2
    gcode "G4 P{X}"
}"#;
    let c = load(
        "rename",
        r##"include "one.kdl"
gcode-macro "A" rename-previous="A_1" {
    param "Y" type="number" default=5
    param "Z" type="bool" default=#false
    gcode "A_1 {args} Y={Y}"
}
gcode-macro "A" rename-previous="A_2" { gcode "A_2 X=1" }
gcode-macro "CALLER" { gcode "A" }
"##,
        &[("one.kdl", inc)],
    )
    .unwrap();
    let params = |n: &str| -> Vec<String> {
        let m = c.macros.get(n).unwrap();
        m.params.iter().map(|p| p.name.clone()).collect()
    };
    // The first is A_1, the second (with what `{args}` may hold) A_2.
    assert_eq!(params("A_1"), ["X", "Y"]);
    assert_eq!(params("A_2"), ["Y", "Z", "X"]);
    assert!(params("A").is_empty());
    let a2 = c.macros.get("A_2").unwrap();
    assert!(!a2.visible && c.macros.get("A").unwrap().visible);
    // `{args}` leaves the macro's own parameters out.
    let given = args("x=3 Y=4 Z=true").unwrap();
    let rest = a2.rest_args(&given);
    assert_eq!(line::args_text(&rest), "x=3");
    assert!(c.macros.renamed.is_empty());
}

#[test]
fn rename_previous_overrides_a_builtin() {
    let c = load(
        "rename-builtin",
        r##"
gcode-macro "G28" rename-previous="G28_BASE" {
    param "X" type="bool" default=#false
    gcode "G28_BASE {args}"
}
gcode-macro "SET_FAN_SPEED" rename-previous="FAN_BASE" { gcode "FAN_BASE {args} SPEED=1" }
gcode-macro "SET_FAN_SPEED" rename-previous="FAN_2" { gcode "FAN_2 {args} FAN=part" }
gcode-macro "CALLER" { gcode "SET_FAN_SPEED FAN=part SPEED=0" }
"##,
        &[],
    )
    .unwrap();
    assert_eq!(
        c.macros.renamed,
        [
            ("G28_BASE".to_string(), "G28"),
            ("FAN_BASE".to_string(), "SET_FAN_SPEED")
        ]
    );
    let g = c.macros.get("G28").unwrap();
    let no = |_: &macros::Expr| Ok(Value::Bool(false));
    let a = line::classic_args(" X Z0").unwrap();
    assert_eq!(g.bind(&a, no).unwrap(), [Value::Bool(true)]);
    assert_eq!(line::args_text(&g.rest_args(&a)), "Z0");
    // As a front end writes a macro's call.
    let a = line::classic_args(" X=false Z=0").unwrap();
    assert_eq!(g.bind(&a, no).unwrap(), [Value::Bool(false)]);
    assert_eq!(line::args_text(&g.rest_args(&a)), "Z0");
    // Written so, a bool is true or false, as for any macro.
    let a = line::classic_args(" X=0").unwrap();
    assert!(g.bind(&a, no).unwrap_err().contains("true or false"));
    // The one over a macro over a built-in takes any argument, too.
    assert!(c.macros.get("SET_FAN_SPEED").unwrap().rest.unwrap().any);
}

#[test]
fn rename_previous_errors() {
    let e = |t: &str, extra: &str| error(&format!("rename-err-{t}"), extra).3;
    let m = |name: &str, new: &str, body: &str| {
        format!("gcode-macro \"{name}\" rename-previous=\"{new}\" {{ gcode \"{body}\" }}\n")
    };
    let plain = |name: &str| format!("gcode-macro \"{name}\" {{ gcode \"G4 P1\" }}\n");
    for (t, extra, want) in [
        ("none", m("A", "A_1", "G4 P1"), "there is no A before"),
        ("after", m("A", "A_1", "G4 P1") + &plain("B"), "there is no A before"),
        ("number", m("M600", "M600_1", "G4 P1"), "no built-in command `M600`"),
        ("harmless", m("SET_PRINT_STATS_INFO", "S", "G4 P1"), "skipped as harmless"),
        ("move", m("G1", "G1_BASE", "G4 P1"), "cannot be overridden"),
        ("stop", m("M112", "M112_BASE", "G4 P1"), "cannot be overridden"),
        ("no-prop", plain("SET_FAN_SPEED"), "rename-previous=\"SET_FAN_SPEED_BASE\""),
        ("new-name", m("G28", "g28", "G4 P1"), "invalid renamed command name"),
        ("new-builtin", m("G28", "SET_LED", "G4 P1"), "built-in command"),
        ("taken", plain("B") + &m("G28", "B", "G4 P1"), "is used twice"),
        ("itself", m("G28", "G28", "G4 P1"), "invalid renamed command name"),
        ("loop", m("G28", "G28_BASE", "G4 P1\\ng28 X"), "`G28_BASE`"),
        ("loop-n", m("G28", "G28_BASE", "N5 G28"), "`G28_BASE`"),
        ("object", m("EXCLUDE_OBJECT", "EX", "G4 P1"), "cannot be overridden"),
        ("loop-ext", m("SET_LED", "LED_BASE", "SET_LED {args}"), "`LED_BASE`"),
        ("args", "gcode-macro \"A\" { gcode \"ECHO {args}\" }".into(), "unknown name"),
        (
            "let",
            m("G28", "G28_BASE", "LET args=1\\nG28_BASE {args}"),
            "use another name",
        ),
        (
            "own",
            "gcode-macro \"A\" { param \"X\" type=\"number\"; gcode \"G4 P1\" }\n\
             gcode-macro \"A\" rename-previous=\"A_1\" { param \"X\" type=\"number\"; gcode \"A_1 {args}\" }"
                .into(),
            "write `X={X}`",
        ),
    ] {
        let got = e(t, &extra);
        assert!(got.contains(want), "{t}: {got}");
    }
}

/// `check --effective` prints both nodes in order: the text loads the same.
#[test]
fn an_override_survives_the_effective_text() {
    let extra = r#"
gcode-macro "A" { gcode "G4 P1" }
gcode-macro "A" rename-previous="A_1" { gcode "A_1" }
gcode-macro "G28" rename-previous="G28_BASE" { gcode "G28_BASE {args}" }
"#;
    let c = load("effective", extra, &[]).unwrap();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("macros-effective");
    let opts = LoadOptions {
        board_dirs: vec![root().join("configs/boards")],
        include_dirs: vec![root().join("configs/printers")],
        ..Default::default()
    };
    let text = PrinterConfig::effective(dir.join("top.kdl"), &opts).unwrap();
    std::fs::write(dir.join("effective.kdl"), &text).unwrap();
    let d = PrinterConfig::load(dir.join("effective.kdl"), &opts).unwrap();
    let names = |c: &PrinterConfig| -> Vec<String> {
        c.macros.list.iter().map(|m| m.name.clone()).collect()
    };
    assert_eq!(names(&c), names(&d));
    assert_eq!(c.macros.renamed, d.macros.renamed);
}

/// The web console completes command names from a list of its own, which
/// must be the built-in commands.
#[test]
fn the_web_console_completes_the_builtin_commands() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../web/src/lib/panels/printing/builtin-commands.ts"
    );
    let text = std::fs::read_to_string(path).unwrap();
    let names: Vec<&str> = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix('\'')?.strip_suffix("',"))
        .collect();
    assert_eq!(names, kiseki_config::macros::BUILTIN_COMMANDS);
}
