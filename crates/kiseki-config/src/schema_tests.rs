// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The printer config schema (`schema/printer.schema.kdl`) held against
//! the parser: the drift checks of the Setup schema
//! (`docs/config.md`, "The schema"; `kiseki_kdl::schema::check`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::{LoadOptions, PrinterConfig, SCHEMA};
use kiseki_kdl::recorder;
use kiseki_kdl::schema::{Schema, check};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn schema() -> Schema {
    Schema::parse_all(
        &SCHEMA
            .iter()
            .map(|(n, t)| (Path::new(*n), *t))
            .collect::<Vec<_>>(),
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

/// The printer config files of `configs/` (not boards, not plugin
/// manifests).
fn config_files() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for d in ["printers", "machines", "sim"] {
        let mut v: Vec<PathBuf> = std::fs::read_dir(root().join("configs").join(d))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| is_config(p))
            .collect();
        v.sort();
        out.extend(v);
    }
    out
}

fn is_config(p: &Path) -> bool {
    let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
    n.ends_with(".kdl") && !n.ends_with(kiseki_board::FILE_SUFFIX) && n != "plugin.kdl"
}

fn opts() -> LoadOptions {
    LoadOptions {
        board_dirs: vec![root().join("configs/boards"), root().join("configs/sim")],
        include_dirs: vec![root().join("configs")],
        package: None,
        ..LoadOptions::default()
    }
}

/// Load `path` with the recorder on; the diagnostics (errors and
/// warnings) and the recording of the printer config files.
fn record(paths: &[PathBuf]) -> (Vec<kiseki_kdl::Diagnostic>, recorder::Recording) {
    // Read the schema's marks first: the recorder would take its files for
    // printer configs.
    crate::overlay::marks().unwrap();
    recorder::start();
    let mut diags = Vec::new();
    for p in paths {
        match PrinterConfig::load(p, &opts()) {
            Ok(c) => diags.extend(c.warnings),
            Err(e) => diags.extend(e.0),
        }
    }
    (diags, recorder::finish(is_config))
}

fn fixture(name: &str, text: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kiseki-schema-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("printer.kdl");
    std::fs::write(&p, text).unwrap();
    p
}

/// A diagnostic that says the vocabulary was not followed.
fn vocabulary_problem(d: &kiseki_kdl::Diagnostic) -> bool {
    let m = &d.message;
    m.contains("unknown node")
        || m.contains("unknown property")
        || m.contains("unknown value")
        || m.contains("takes no children")
        || m.contains("takes no properties")
        || m.contains("` takes ") && m.contains("argument")
        || m.contains("duplicate property")
        || m.contains("type annotations")
}

fn fail(what: &str, problems: &[String]) {
    assert!(
        problems.is_empty(),
        "{what}: {} problems\n{}",
        problems.len(),
        problems.join("\n")
    );
}

#[test]
fn schema_parses() {
    let s = schema();
    assert_eq!(s.kind, "printer");
}

/// Every node, property and argument of every printer config in
/// `configs/` is in the schema.
#[test]
fn configs_are_covered() {
    let s = schema();
    let mut out = Vec::new();
    for f in config_files() {
        let src = std::fs::read_to_string(&f).unwrap();
        out.extend(check::file_coverage(&s, &f, &src));
    }
    fail("configs/ against the schema", &out);
}

/// The vocabulary the parser checked while loading every config of
/// `configs/` equals the schema's at every path it saw.
#[test]
fn configs_recorded_vocabulary_matches() {
    let s = schema();
    let (_, rec) = record(&config_files());
    fail(
        "parser (configs/) against the schema",
        &check::against_recording(&s, &rec),
    );
}

/// The examples of every schema node, put together, load with no
/// vocabulary diagnostic, every schema node reaches the parser, and what
/// the parser checked equals the schema.
#[test]
fn examples_follow_the_parser() {
    let s = schema();
    let p = fixture("examples", &check::fixture(&s, false));
    let (diags, rec) = record(std::slice::from_ref(&p));
    let mut out: Vec<String> = diags
        .iter()
        .filter(|d| vocabulary_problem(d))
        .map(|d| d.to_string().replace('\n', " | "))
        .collect();
    out.extend(check::every_node_seen(&s, &rec));
    out.extend(check::against_recording(&s, &rec));
    let _ = std::fs::remove_dir_all(p.parent().unwrap());
    fail("schema examples", &out);
}

/// With a probe child in every node, the parser lists the children it
/// allows in each: they equal the schema's.
#[test]
fn children_follow_the_parser() {
    let s = schema();
    let p = fixture("probe", &check::fixture(&s, true));
    let (_, rec) = record(std::slice::from_ref(&p));
    let mut out = check::against_recording(&s, &rec);
    for n in s.nodes.iter().filter(|n| !n.open && n.fixture) {
        if !rec.allowed.contains_key(&n.path())
            && (!n.values.is_empty() || s.children_of(&n.path()).next().is_some())
        {
            out.push(format!(
                "`{}`: the parser listed no children for the probe",
                n.path()
            ));
        }
    }
    let _ = std::fs::remove_dir_all(p.parent().unwrap());
    fail("children against the parser", &out);
}

/// Every `overridable` mark is on a setting the parser knows, and a mark on
/// one it does not know is found.
#[test]
fn marks_name_settings_of_the_parser() {
    let mut s = schema();
    let p = fixture("marks", &check::fixture(&s, true));
    let (_, rec) = record(std::slice::from_ref(&p));
    let _ = std::fs::remove_dir_all(p.parent().unwrap());
    assert_eq!(s.overridable(), ["eddy-probe/calibration"]);
    fail("overridable marks", &check::marks(&s, &rec));
    let i = s.nodes.iter().position(|n| n.path() == "eddy-probe");
    let n = &mut s.nodes[i.unwrap()];
    let mut f = n.values[0].clone();
    f.overridable = true;
    n.values.push(f.clone());
    f.name = "no-such-setting".into();
    n.values.push(f.clone());
    n.props.push(f);
    let bad = check::marks(&s, &rec);
    assert_eq!(bad.len(), 2, "{bad:?}");
    assert!(bad[0].contains("`eddy-probe/no-such-setting`"), "{bad:?}");
    assert!(bad[1].contains("`eddy-probe/no-such-setting=`"), "{bad:?}");
}

/// `repeat` equals the merge rule of every parent and child.
#[test]
fn cardinality_follows_the_merge_rules() {
    let s = schema();
    let skip = [("", "include"), ("", "remove"), ("", "format-version")];
    fail(
        "cardinality",
        &check::cardinality(&s, &crate::parse::MERGE_RULES, &skip),
    );
}

/// Every `doc` link names a heading that exists.
#[test]
fn doc_links_resolve() {
    fail(
        "doc links",
        &check::doc_links(&schema(), &root().join("docs")),
    );
}

/// Not a check: prints the probe fixture, its diagnostics and the
/// recording, for working on the schema
/// (`cargo nextest run --run-ignored only -E 'test(=schema_tests::debug_fixture)' --no-capture`).
#[test]
#[ignore = "a tool for working on the schema"]
fn debug_fixture() {
    let s = schema();
    let f = check::fixture(&s, true);
    eprintln!("FIXTURE:\n{f}");
    let p = fixture("debug", &f);
    let (d, rec) = record(std::slice::from_ref(&p));
    for x in d {
        eprintln!("{x}");
    }
    eprintln!("{rec:#?}");
    let _ = std::fs::remove_dir_all(p.parent().unwrap());
}
