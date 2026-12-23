// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `plugin` nodes and `plugin.kdl` manifests at config load: options
//! against the manifest, collisions in the dispatch table, macro calls to
//! plugin commands and `printer.ext.<plugin>.<field>` typed from the
//! manifest; every error with its file, line and column.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::macros::{Expr, Num, StateRef, StepKind, Type, Value};
use kiseki_config::plugin::{Extension, Need};
use kiseki_config::*;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn opts() -> LoadOptions {
    LoadOptions {
        board_dirs: vec![root().join("configs/boards")],
        include_dirs: vec![root().join("configs/printers")],
        ..Default::default()
    }
}

const MANIFEST: &str = r#"plugin "tune" version="1.2.0" api=0 license="GPL-3.0-or-later"
extension exec="bin/tune-host"
needs "motion" "excite" "stream:accel"
command "TUNE_SWEEP" group="calibration" {
    description "Sweep"
    param "AXIS" type="string" default="x"
    param "FREQ" type="number" default=50 min=1 max=200
    param "HZ" type="number" required=#true
    param "RAW" type="bool" default=#false
}
object {
    field "busy" type="bool"
    field "count" type="number"
}
option "keep" type="number" default=10 min=1 max=50
option "label" type="string"
"#;

/// A directory with `top.kdl` (the test fixture printer plus `extra`) and
/// `files` (paths relative to it, directories made).
fn load(test: &str, extra: &str, files: &[(&str, &str)]) -> Result<PrinterConfig, Error> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("plugins-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let top = format!("format-version 1\ninclude \"ender3-skr-mini-test-fixture.kdl\"\n{extra}");
    std::fs::write(dir.join("top.kdl"), top).unwrap();
    for (n, t) in files {
        let p = dir.join(n);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, t).unwrap();
    }
    PrinterConfig::load(dir.join("top.kdl"), &opts())
}

/// The tune plugin, named with `body` inside its node, plus `extra`.
fn with_tune(test: &str, body: &str, extra: &str) -> Result<PrinterConfig, Error> {
    load(
        test,
        &format!("plugin \"tune\" path=\"plugins/tune\" {{\n{body}\n}}\n{extra}"),
        &[("plugins/tune/plugin.kdl", MANIFEST)],
    )
}

/// A plugin node in an included file in another directory: its `path` is
/// relative to that file; the including file merges an option into it.
#[test]
fn a_plugin_of_an_included_file_finds_its_directory_beside_it() {
    let c = load(
        "inc-path",
        "include \"lib/plugins.kdl\"\nplugin \"tune\" { keep 20; }\n",
        &[
            (
                "lib/plugins.kdl",
                "format-version 1\nplugin \"tune\" path=\"tune\" {\n    label \"a\"\n}\n",
            ),
            ("lib/tune/plugin.kdl", MANIFEST),
        ],
    )
    .unwrap();
    let p = &c.plugins[0];
    assert!(p.manifest.file.ends_with("lib/tune/plugin.kdl"));
    assert_eq!(p.option("keep"), Some(&Value::Number(Num::int(20))));
    assert_eq!(p.option("label"), Some(&Value::Str("a".into())));
}

/// The errors as `file:line:col: message`, one per line.
fn errors(r: Result<PrinterConfig, Error>) -> String {
    let e = match r {
        Ok(_) => panic!("expected an error"),
        Err(e) => e,
    };
    e.0.iter()
        .map(|d| {
            let (l, c) = d.location.unwrap_or((0, 0));
            format!(
                "{}:{l}:{c}: {}",
                d.file.file_name().unwrap().to_string_lossy(),
                d.message
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn the_example_sim_config_loads_with_its_plugin() {
    let c = PrinterConfig::load(root().join("configs/sim/ender3-plugin.kdl"), &opts()).unwrap();
    let p = &c.plugins[0];
    assert_eq!(p.name, "example");
    assert_eq!(p.manifest.version, "0.1.0");
    assert_eq!(
        p.manifest.extension,
        Some(Extension::Python("kiseki_example.ext".into()))
    );
    assert_eq!(p.manifest.needs[1], Need::Stream("accel".into()));
    assert_eq!(
        p.option("sweeps-to-keep"),
        Some(&Value::Number(Num::int(3)))
    );
    assert_eq!(p.option("keep-raw-data"), Some(&Value::Bool(false)));
    let (pp, cmd) = c.plugin_command("EXAMPLE_SWEEP").unwrap();
    assert_eq!(pp.name, "example");
    assert_eq!(cmd.params.len(), 3);
    assert_eq!(cmd.params[2].max, Some(Num::int(200)));
    assert!(c.plugin_command("SWEEP_X").is_none());
    assert!(c.macros.get("SWEEP_X").is_some());
    let s = c.summary();
    assert!(
        s.contains("plugin example 0.1.0 (MPL-2.0, api 0)")
            && s.contains(
                "needs: moves the machine, sets its heaters and fans, reads the accelerometer"
            )
            && s.contains("commands: EXAMPLE_SWEEP, EXAMPLE_RESET"),
        "{s}"
    );
}

/// What `ks-printer check` shows of the two driver words.
#[test]
fn reading_and_writing_driver_registers_are_two_needs() {
    let summary = |tag: &str, word: &str| {
        let m = format!("plugin \"tune\" version=\"1\" api=0 license=\"MIT\"\nneeds \"{word}\"");
        let c = load(tag, "plugin \"tune\" path=\"p\"", &[("p/plugin.kdl", &m)]).unwrap();
        assert_eq!(c.plugins[0].manifest.needs[0].word(), word);
        c.summary()
    };
    let s = summary("needs-read", "driver-registers");
    assert!(s.contains("needs: reads stepper driver registers"), "{s}");
    assert!(!s.contains("writes stepper"), "{s}");
    let s = summary("needs-write", "driver-write");
    assert!(
        s.contains("needs: writes stepper driver registers (a microstep table can heat a motor")
            && s.contains("until the motor supply is off)")
            && !s.contains("reads stepper"),
        "{s}"
    );
}

#[test]
fn options_are_checked_against_the_manifest() {
    let c = with_tune("opts-ok", "label \"a\"\nkeep 20", "").unwrap();
    let p = &c.plugins[0];
    assert_eq!(p.options[0], ("keep".into(), Value::Number(Num::int(20))));
    assert_eq!(p.options[1], ("label".into(), Value::Str("a".into())));
    assert_eq!(
        errors(with_tune("opts-unknown", "label \"a\"\nkeeep 2", "")),
        "top.kdl:5:1: plugin tune has no option `keeep`"
    );
    assert_eq!(
        errors(with_tune("opts-type", "label \"a\"\nkeep \"2\"", "")),
        "top.kdl:5:6: `\"2\"` is not a number"
    );
    assert_eq!(
        errors(with_tune("opts-range", "label \"a\"\nkeep 51", "")),
        "top.kdl:5:6: option `keep`: 51 is above the maximum 50"
    );
    assert_eq!(
        errors(with_tune("opts-missing", "", "")),
        "top.kdl:3:1: plugin tune: option `label` has no default and is not given"
    );
}

#[test]
fn the_manifest_is_found_and_named() {
    assert!(
        errors(load("no-manifest", "plugin \"tune\" path=\"nowhere\"", &[]))
            .starts_with("top.kdl:3:15: plugin manifest `"),
    );
    assert_eq!(
        errors(load(
            "other-name",
            "plugin \"other\" path=\"p\"",
            &[("p/plugin.kdl", MANIFEST)]
        ))
        .lines()
        .next()
        .unwrap()
        .split(" is `")
        .next()
        .unwrap(),
        "top.kdl:3:1: the plugin at `".to_string()
            + &Path::new(env!("CARGO_TARGET_TMPDIR"))
                .join("plugins-other-name/p")
                .display()
                .to_string()
            + "`"
    );
    // An error in the manifest is the manifest's.
    assert_eq!(
        errors(load(
            "bad-manifest",
            "plugin \"tune\" path=\"p\"",
            &[(
                "p/plugin.kdl",
                "plugin \"tune\" version=\"1\" api=0 license=\"MIT\"\nneeds \"fly\""
            )]
        )),
        "plugin.kdl:2:7: unknown need `fly`"
    );
    // An absolute path, and `remove` takes the node out as any named node.
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("plugins-abs-manifest");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("plugin.kdl"), MANIFEST).unwrap();
    let c = load(
        "abs",
        &format!(
            "plugin \"tune\" path=\"{}\" {{\n label \"x\"\n}}",
            dir.display()
        ),
        &[],
    )
    .unwrap();
    assert_eq!(c.plugins[0].dir, dir);
    let c = load("removed", "remove \"plugin\" \"example\"", &[]);
    // The fixture has no plugin: removing one that is not there is an error.
    assert!(errors(c).contains("example"));
}

/// `remove` takes a plugin out of an included file: no plugin, no command
/// in the dispatch table. A plugin that is not installed (no manifest) is
/// then not read, so the removal clears it.
#[test]
fn remove_takes_an_included_plugin_out_and_its_manifest_is_not_read() {
    let top = "include \"base.kdl\"\nremove \"plugin\" \"tune\"";
    let c = load(
        "remove-included",
        top,
        &[
            (
                "base.kdl",
                "format-version 1\nplugin \"tune\" path=\"p\" {\n label \"x\"\n}",
            ),
            ("p/plugin.kdl", MANIFEST),
        ],
    )
    .unwrap();
    assert!(c.plugins.is_empty());
    assert!(c.plugin_command("TUNE_SWEEP").is_none());
    let c = load(
        "remove-broken",
        top,
        &[(
            "base.kdl",
            "format-version 1\nplugin \"tune\" path=\"nowhere\"",
        )],
    )
    .unwrap();
    assert!(c.plugins.is_empty());
    // Not removed: the same base fails at its manifest.
    let e = errors(load(
        "kept-broken",
        "include \"base.kdl\"",
        &[(
            "base.kdl",
            "format-version 1\nplugin \"tune\" path=\"nowhere\"",
        )],
    ));
    assert!(e.starts_with("base.kdl:2:"), "{e}");
}

#[test]
fn a_manifest_must_be_a_small_regular_file() {
    // A directory named `plugin.kdl`.
    let e = errors(load(
        "manifest-dir",
        "plugin \"tune\" path=\"p\"",
        &[("p/plugin.kdl/x", "")],
    ));
    assert!(e.contains("not a regular file"), "{e}");
    let big = format!("{MANIFEST}\n// {}\n", "x".repeat(1 << 20));
    let e = errors(load(
        "manifest-big",
        "plugin \"tune\" path=\"p\" {\n label \"x\"\n}",
        &[("p/plugin.kdl", &big)],
    ));
    assert!(e.contains("larger than 1048576 bytes"), "{e}");
}

/// Plugin names that are a namespace of the daemon's API (every first
/// segment of the method table) or `ext` are refused at the manifest's
/// `plugin` node.
#[test]
fn a_plugin_may_not_shadow_an_api_namespace() {
    let mut names: Vec<&str> = kiseki_api::METHODS
        .iter()
        .filter_map(|(m, _)| m.split('.').next())
        .collect();
    names.sort_unstable();
    names.dedup();
    names.push("ext");
    assert!(names.contains(&"machine") && names.contains(&"job"));
    for n in names {
        let m = "plugin \"X\" version=\"1\" api=0 license=\"MIT\"\n".replace('X', n);
        let e = errors(load(
            &format!("ns-{n}"),
            &format!("plugin \"{n}\" path=\"p\""),
            &[("p/plugin.kdl", &m)],
        ));
        assert!(
            e.contains(&format!(
                "plugin.kdl:1:1: plugin name `{n}` is a namespace of the daemon's API"
            )),
            "{n}: {e}"
        );
    }
    // A name that is not one loads.
    let m = "plugin \"machines\" version=\"1\" api=0 license=\"MIT\"\n";
    load(
        "ns-ok",
        "plugin \"machines\" path=\"p\"",
        &[("p/plugin.kdl", m)],
    )
    .unwrap();
}

#[test]
fn a_plugin_command_may_not_be_a_word_the_gcode_layer_skips() {
    let m = MANIFEST.replace("TUNE_SWEEP", "SET_PRINT_STATS_INFO");
    let e = errors(load(
        "harmless",
        "plugin \"tune\" path=\"p\" {\n label \"x\"\n}",
        &[("p/plugin.kdl", &m)],
    ));
    assert!(
        e.starts_with("plugin.kdl:4:1: command `SET_PRINT_STATS_INFO` has the name of a command the G-code layer skips"),
        "{e}"
    );
}

#[test]
fn plugin_commands_collide_with_macros_and_each_other_and_builtins() {
    assert_eq!(
        errors(with_tune(
            "vs-macro",
            "label \"a\"",
            "gcode-macro \"TUNE_SWEEP\" {\n    gcode \"G4 P1\"\n}"
        ))
        .split(" (")
        .next()
        .unwrap(),
        "top.kdl:6:1: macro TUNE_SWEEP has the name of a command of plugin tune"
    );
    let second = MANIFEST
        .replace("plugin \"tune\"", "plugin \"tune2\"")
        .replace("option \"label\" type=\"string\"\n", "");
    assert_eq!(
        errors(load(
            "two-plugins",
            "plugin \"tune\" path=\"a\" {\n label \"x\"\n}\nplugin \"tune2\" path=\"b\"",
            &[("a/plugin.kdl", MANIFEST), ("b/plugin.kdl", &second)]
        ))
        .split(" (")
        .next()
        .unwrap(),
        "top.kdl:6:1: plugin tune2: command TUNE_SWEEP is also a command of plugin tune"
    );
    let builtin = MANIFEST.replace("TUNE_SWEEP", "SET_FAN_SPEED");
    assert_eq!(
        errors(load(
            "builtin",
            "plugin \"tune\" path=\"a\" {\n label \"x\"\n}",
            &[("a/plugin.kdl", &builtin)]
        )),
        "plugin.kdl:4:1: command `SET_FAN_SPEED` has the name of a built-in command"
    );
}

#[test]
fn macro_calls_to_plugin_commands_are_type_checked() {
    let body = |g: &str| {
        format!("gcode-macro \"GO\" {{\n    gcode \"\"\"\n        {g}\n        \"\"\"\n}}")
    };
    let ok = with_tune(
        "call-ok",
        "label \"a\"",
        &body("TUNE_SWEEP HZ=5 freq={1 + 2} AXIS=y"),
    )
    .unwrap();
    let m = ok.macros.get("GO").unwrap();
    assert!(matches!(m.steps[0].kind, StepKind::Call(_)));
    for (tag, call, want) in [
        (
            "unknown",
            "TUNE_SWEEP HZ=5 FRQ=3",
            "TUNE_SWEEP: unknown parameter `FRQ`",
        ),
        (
            "type",
            "TUNE_SWEEP HZ=fast",
            "TUNE_SWEEP: HZ needs a number, found `fast`",
        ),
        (
            "range",
            "TUNE_SWEEP HZ=5 FREQ=500",
            "TUNE_SWEEP: FREQ=500 is above its maximum 200",
        ),
        (
            "required",
            "TUNE_SWEEP FREQ=5",
            "TUNE_SWEEP: HZ is required",
        ),
        (
            "bare",
            "TUNE_SWEEP HZ=5 foo",
            "TUNE_SWEEP: `foo` is not KEY=VALUE",
        ),
        ("glued", "TUNE_SWEEP=1", "`=1`: no spaces around `=`"),
        (
            "bool",
            "TUNE_SWEEP HZ=1 RAW=yes",
            "TUNE_SWEEP: RAW is a bool: true or false, not `yes`",
        ),
    ] {
        let e = errors(with_tune(tag, "label \"a\"", &body(call)));
        assert!(e.contains(&format!("macro GO: {want}")), "{tag}: {e}");
        assert!(e.starts_with("top.kdl:8:"), "{tag}: {e}");
    }
    // The same literal checks hold for a call to a macro.
    let e = errors(load(
        "macro-range",
        "gcode-macro \"A\" {\n    param \"N\" type=\"number\" default=1 max=2\n    gcode \"G4 P1\"\n}\ngcode-macro \"B\" {\n    gcode \"\"\"\n        A N=3\n        \"\"\"\n}",
        &[],
    ));
    assert_eq!(e, "top.kdl:9:9: macro B: A: N=3 is above its maximum 2");
}

#[test]
fn printer_ext_is_typed_from_the_manifest_object() {
    let ok = with_tune(
        "ext-ok",
        "label \"a\"",
        "gcode-macro \"GO\" {\n    gcode \"\"\"\n        IF {printer.ext.tune.busy}\n          ECHO busy {printer.ext.tune.count + 1}\n        END\n        ECHO {printer.ext.other.anything}\n        \"\"\"\n}",
    )
    .unwrap();
    let m = ok.macros.get("GO").unwrap();
    let StepKind::If { cond, .. } = &m.steps[0].kind else {
        panic!("{:?}", m.steps[0]);
    };
    assert_eq!(
        cond,
        &Expr::State(StateRef::Ext {
            name: "tune".into(),
            key: "busy".into(),
            ty: Type::Bool
        })
    );
    let e = errors(with_tune(
        "ext-undeclared",
        "label \"a\"",
        "gcode-macro \"GO\" {\n    gcode \"ECHO {printer.ext.tune.bsy}\"\n}",
    ));
    assert!(
        e.starts_with("top.kdl:7:18:")
            && e.contains(
                "unknown printer name `printer.ext.tune.bsy`: plugin tune declares no field `bsy`"
            )
            && e.contains("fields: busy, count"),
        "{e}"
    );
    let e = errors(with_tune(
        "ext-type",
        "label \"a\"",
        "gcode-macro \"GO\" {\n    gcode \"\"\"\n        IF {printer.ext.tune.count}\n        END\n        \"\"\"\n}",
    ));
    assert!(
        e.contains("IF needs a bool expression, this is a number"),
        "{e}"
    );
    // Without a manifest object: any key, a string (as before).
    let no_object = MANIFEST.split("object {").next().unwrap().to_string()
        + "option \"label\" type=\"string\"\n";
    let c = load(
        "ext-no-object",
        "plugin \"tune\" path=\"p\" {\n label \"x\"\n}\ngcode-macro \"GO\" {\n    gcode \"ECHO {printer.ext.tune.whatever}\"\n}",
        &[("p/plugin.kdl", &no_object)],
    )
    .unwrap();
    let StepKind::Echo(t) = &c.macros.get("GO").unwrap().steps[0].kind else {
        panic!()
    };
    assert!(
        t.exprs()
            .any(|e| matches!(e, Expr::State(StateRef::Ext { ty: Type::Str, .. })))
    );
}
