// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `PrinterConfig::effective` (`ks-printer check --effective`, K-807): the
//! printed merged config loads to the same typed config.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::*;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let t = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &t);
        } else if !e.file_name().to_string_lossy().ends_with(".saved-data.kdl") {
            // Not the local, untracked saved data.
            std::fs::copy(e.path(), t).unwrap();
        }
    }
}

/// A fresh directory for `test`.
fn fresh(test: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("effective-{test}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// `s` without what names where a value was written (`Origin`, `Spots`,
/// diagnostics, a macro body's file and lines, a board's map of origins,
/// the config's own file name):
/// those differ between the
/// layered files and the printed one by design.
fn without_locations(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    // The end of the value starting at `i`: a string, or up to the next
    // `,`/closing bracket at its own depth.
    let skip_value = |mut i: usize| -> usize {
        let mut depth = 0i32;
        while i < b.len() {
            match b[i] {
                b'"' => {
                    i += 1;
                    while i < b.len() && b[i] != b'"' {
                        i += if b[i] == b'\\' { 2 } else { 1 };
                    }
                }
                b'{' | b'(' | b'[' => depth += 1,
                b'}' | b')' | b']' if depth == 0 => return i,
                b'}' | b')' | b']' => {
                    depth -= 1;
                    if depth == 0 {
                        return i + 1;
                    }
                }
                b',' if depth == 0 => return i,
                _ => {}
            }
            i += 1;
        }
        i
    };
    while i < b.len() {
        if b[i] == b'"' {
            let start = i;
            i += 1;
            while i < b.len() && b[i] != b'"' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i += 1;
            out.push_str(&s[start..i.min(s.len())]);
            continue;
        }
        let rest = &s[i..];
        if let Some(t) = ["Origin {", "Spots {", "Diagnostic {"]
            .iter()
            .find(|t| rest.starts_with(**t))
        {
            out.push('_');
            i = skip_value(i + t.len() - 1);
            continue;
        }
        // A board's `origins` is a hash map: its order changes per load. A
        // macro's `file` and its steps' `line` name where its body was
        // written (the body itself is compared through its steps).
        let field = i > 0 && b[i - 1] == b' ';
        if let Some(t) = [
            "body_src: ",
            "body_line: ",
            "body_one_line: ",
            "origins: ",
            "line: ",
            "file: ",
        ]
        .iter()
        .find(|t| field && rest.starts_with(**t))
        {
            out.push_str(t);
            out.push('_');
            i = skip_value(i + t.len());
            continue;
        }
        let c = rest.chars().next().unwrap();
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// `want == got`, else a panic showing where they part.
fn same(want: &str, got: &str, what: &str) {
    if want == got {
        return;
    }
    let at = want
        .bytes()
        .zip(got.bytes())
        .position(|(x, y)| x != y)
        .unwrap_or(want.len().min(got.len()));
    let from = at.saturating_sub(300);
    panic!(
        "differs at {at}\nwant: ...{}\ngot:  ...{}\n{what}",
        &want[from..(at + 300).min(want.len())],
        &got[from..(at + 300).min(got.len())],
    );
}

fn typed(path: &Path) -> String {
    let mut c = PrinterConfig::load(path, &LoadOptions::default())
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    // The layering's warnings (a `remove` of a node its file defined) are
    // gone once merged; the rest are compared through the values.
    c.warnings.clear();
    without_locations(&format!("{c:?}"))
}

/// Every config in `configs/printers`, `configs/machines` and
/// `configs/sim`, printed merged and saved under its own name in a copy of
/// the tree, loads to the same typed config (locations aside).
#[test]
fn every_config_prints_to_text_that_loads_the_same() {
    let d = fresh("all");
    let (a, b) = (d.join("a"), d.join("b"));
    copy_dir(&root().join("configs"), &a);
    copy_dir(&root().join("configs"), &b);
    let mut n = 0;
    for dir in ["printers", "machines", "sim"] {
        let mut files: Vec<PathBuf> = std::fs::read_dir(a.join(dir))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                let n = p.file_name().unwrap().to_string_lossy();
                n.ends_with(".kdl") && !n.ends_with(".board.kdl") && !n.ends_with(".eddy-probe.kdl")
            })
            .collect();
        files.sort();
        for fa in files {
            let rel = fa.strip_prefix(&a).unwrap();
            let fb = b.join(rel);
            let text = PrinterConfig::effective(&fa, &LoadOptions::default())
                .unwrap_or_else(|e| panic!("{}: {e}", fa.display()));
            assert!(!text.contains("\ninclude "), "{}: {text}", rel.display());
            std::fs::write(&fb, &text).unwrap();
            let want = typed(&fa).replace(&a.display().to_string(), &b.display().to_string());
            let got = typed(&fb);
            same(
                &want,
                &got,
                &format!("{}\n--- text ---\n{text}", rel.display()),
            );
            n += 1;
        }
    }
    assert!(n >= 15, "{n} configs");
}

/// Every line names the file and line that wrote it, a value written in
/// another file than its node too; a relative path written in an included
/// file in another directory is rewritten relative to the top file's.
#[test]
fn lines_name_where_they_were_written_and_paths_follow() {
    let d = fresh("paths");
    let fixture =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    std::fs::create_dir_all(d.join("sub")).unwrap();
    std::fs::write(
        d.join("sub/base.kdl"),
        format!("{fixture}gcode-macro \"HELLO\" {{\n    gcode file=\"hello.gcode\"\n}}\n"),
    )
    .unwrap();
    std::fs::write(d.join("sub/hello.gcode"), "M117 hello\n").unwrap();
    let base_lines = fixture.lines().count();
    let top = "format-version 1\ninclude \"sub/base.kdl\"\nstepper \"stepper-x\" {\n    run-current 0.6\n}\nkinematics {\n    remove square-corner-velocity\n}\n";
    // The fixture may not set it: then nothing to remove.
    let top = if fixture.contains("square-corner-velocity") {
        top.to_string()
    } else {
        top.replace("kinematics {\n    remove square-corner-velocity\n}\n", "")
    };
    std::fs::write(d.join("top.kdl"), &top).unwrap();
    let opts = LoadOptions {
        board_dirs: vec![root().join("configs/boards")],
        ..Default::default()
    };
    let text = PrinterConfig::effective(d.join("top.kdl"), &opts).unwrap();
    println!("{text}");
    assert!(
        text.contains(&format!(
            "    gcode file=\"sub/hello.gcode\"  // sub/base.kdl:{}, file= rewritten from \"hello.gcode\" (relative to sub/base.kdl)",
            base_lines + 2
        )),
        "{text}"
    );
    assert!(
        text.contains("    run-current 0.6  // top.kdl:4\n"),
        "{text}"
    );
    assert!(!text.contains("square-corner-velocity"), "{text}");
    assert!(
        text.contains("stepper \"stepper-x\" motor=\"main:X\" {  // sub/base.kdl:"),
        "{text}"
    );
    // It loads beside the top file to the same config.
    std::fs::write(d.join("eff.kdl"), &text).unwrap();
    let load = |f: &str| {
        let mut c = PrinterConfig::load(d.join(f), &opts).unwrap();
        c.warnings.clear();
        c.file = PathBuf::new();
        c.saved_data = PathBuf::new();
        if let Some(p) = c.eddy_probe.as_mut() {
            p.calibration_file = PathBuf::new();
        }
        without_locations(&format!("{c:?}"))
    };
    same(&load("top.kdl"), &load("eff.kdl"), &text);
    // A merge error: no text, the error.
    std::fs::write(
        d.join("bad.kdl"),
        "format-version 1\ninclude \"sub/base.kdl\"\nremove stepper \"nope\"\n",
    )
    .unwrap();
    let e = PrinterConfig::effective(d.join("bad.kdl"), &opts).unwrap_err();
    assert!(
        e.to_string().contains("cannot remove stepper \"nope\""),
        "{e}"
    );
}

/// A plugin's `path=` written in a subdirectory is rewritten, a file from
/// an `--include-dir` gets absolute paths, a `~` path is rewritten where
/// its loader reads it beside the file (`gcode file=`), and the comments
/// name the files without `dir/..`.
#[test]
fn plugin_include_dir_and_tilde_paths_follow() {
    let d = fresh("plugin");
    let (top, lib) = (d.join("top"), d.join("lib"));
    for p in ["top/a/b", "top/a/~", "lib"] {
        std::fs::create_dir_all(d.join(p)).unwrap();
    }
    copy_dir(
        &root().join("configs/sim/plugin-example"),
        &top.join("a/plugin-example"),
    );
    std::fs::copy(
        root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
        top.join("fixture.kdl"),
    )
    .unwrap();
    std::fs::write(
        top.join("a/b/two.kdl"),
        "format-version 1\ninclude \"../../fixture.kdl\"\n",
    )
    .unwrap();
    std::fs::write(
        top.join("a/one.kdl"),
        "format-version 1\ninclude \"b/two.kdl\"\ninclude \"lib.kdl\"\nplugin \"example\" path=\"plugin-example\" {\n    sweeps-to-keep 3\n}\ngcode-macro \"TILDE\" {\n    gcode file=\"~/t.gcode\"\n}\n",
    )
    .unwrap();
    std::fs::write(top.join("a/~/t.gcode"), "M117 tilde\n").unwrap();
    std::fs::write(
        lib.join("lib.kdl"),
        "format-version 1\ngcode-macro \"LIB\" {\n    gcode file=\"l.gcode\"\n}\n",
    )
    .unwrap();
    std::fs::write(lib.join("l.gcode"), "M117 lib\n").unwrap();
    std::fs::write(
        top.join("top.kdl"),
        "format-version 1\ninclude \"a/one.kdl\"\n",
    )
    .unwrap();
    let opts = LoadOptions {
        board_dirs: vec![root().join("configs/boards")],
        include_dirs: vec![lib.clone()],
    };
    let text = PrinterConfig::effective(top.join("top.kdl"), &opts).unwrap();
    for want in [
        "path=\"a/plugin-example\"".to_string(),
        "file=\"a/~/t.gcode\"".to_string(),
        format!("file=\"{}\"", lib.join("l.gcode").display()),
        "// fixture.kdl:".to_string(),
    ] {
        assert!(text.contains(&want), "no {want} in {text}");
    }
    assert!(!text.contains("/.."), "{text}");
    std::fs::write(top.join("eff.kdl"), &text).unwrap();
    let load = |f: &str| {
        let mut c = PrinterConfig::load(top.join(f), &opts).unwrap();
        c.warnings.clear();
        c.file = PathBuf::new();
        // Named after the config file.
        c.saved_data = PathBuf::new();
        if let Some(p) = c.eddy_probe.as_mut() {
            p.calibration_file = PathBuf::new();
        }
        // `without_locations` drops every `file:`, the manifest's too.
        let plugins: Vec<PathBuf> = c.plugins.iter().map(|p| p.manifest.file.clone()).collect();
        (plugins, without_locations(&format!("{c:?}")))
    };
    let (want, got) = (load("top.kdl"), load("eff.kdl"));
    assert_eq!(want.0, got.0, "{text}");
    same(&want.1, &got.1, &text);
}

/// The saved data is printed as the last layer, its lines named; a block
/// whose `depends-on` does not hold is not in the text (K-864).
#[test]
fn saved_data_is_shown_as_the_last_layer() {
    let d = fresh("saved");
    std::fs::copy(
        root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
        d.join("top.kdl"),
    )
    .unwrap();
    std::fs::write(
        d.join("top.saved-data.kdl"),
        "format-version 1\nstepper \"stepper-x\" {\n    depends-on stepper \"stepper-x\"\n    run-current 0.61\n}\nstepper \"stepper-y\" {\n    depends-on stepper \"nope\"\n    run-current 0.62\n}\n",
    )
    .unwrap();
    let opts = LoadOptions {
        board_dirs: vec![root().join("configs/boards")],
        ..Default::default()
    };
    let text = PrinterConfig::effective(d.join("top.kdl"), &opts).unwrap();
    assert!(
        text.contains("then its saved data\n// (top.saved-data.kdl) as the last layer"),
        "{text}"
    );
    assert!(
        text.contains("run-current 0.61  // top.saved-data.kdl:4\n"),
        "{text}"
    );
    assert!(
        !text.contains("0.62") && !text.contains("depends-on stepper"),
        "{text}"
    );
}
