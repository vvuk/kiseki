// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Config overlays (`docs/config.md`, "Overlays"): the `overlay` node, its
//! checks at load, and a config with overlays applied.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::eddy_probe::{CalibrationProblem, EddyProbeConfig, FreqMap};
use kiseki_config::*;
use std::path::{Path, PathBuf};

const FIXTURE: &str = "ender3-skr-mini-test-fixture.kdl";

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

/// `files` in a directory of their own; the first is the config.
fn write(test: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("overlays-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (n, t) in files {
        std::fs::write(dir.join(n), t).unwrap();
    }
    dir.join(files[0].0)
}

/// The fixture with `text` after it.
fn on_fixture(text: &str) -> String {
    format!("format-version 1\ninclude \"{FIXTURE}\"\n{text}\n")
}

fn load(test: &str, text: &str) -> Result<PrinterConfig, Error> {
    PrinterConfig::load(write(test, &[("p.kdl", &on_fixture(text))]), &opts())
}

fn errors(test: &str, text: &str) -> Vec<Diagnostic> {
    load(test, text).expect_err("expected an error").0
}

fn probe(c: &PrinterConfig) -> &EddyProbeConfig {
    c.eddy_probe.as_ref().unwrap()
}

/// The words of a `Debug` text, sorted: a hash map in it prints in any
/// order.
fn words(debug: &str) -> Vec<String> {
    let mut w: Vec<String> = debug
        .split([',', ' ', '{', '}', '(', ')', '[', ']'])
        .map(str::to_string)
        .collect();
    w.sort();
    w
}

/// The warnings that name an overlay.
fn of_overlays(c: &PrinterConfig) -> Vec<&Diagnostic> {
    let named = |w: &&Diagnostic| w.message.starts_with("overlay");
    c.warnings.iter().filter(named).collect()
}

/// A calibration of the fixture's probe, told apart by `top` (Hz), as its
/// `calibration { ... }` child and as the saved block.
fn calibration(top: f64) -> (FreqMap, String, String) {
    let c = PrinterConfig::load(root().join("configs/printers").join(FIXTURE), &opts()).unwrap();
    let pts: Vec<(f64, f64)> = (0..=50)
        .map(|i| {
            let h = f64::from(i) * 0.1;
            (h, top + 3.0e5 * (-(h + 2.75) / 2.0).exp())
        })
        .collect();
    let (m, _) = FreqMap::fit(&pts, probe(&c).settings()).unwrap();
    let saved = m.saved_block(probe(&c));
    let at = saved.find("    calibration {").unwrap();
    let child = saved[at..]
        .trim_end()
        .strip_suffix('}')
        .unwrap()
        .to_string();
    (m, child, saved)
}

#[test]
fn an_overlay_is_applied_on_a_config_left_as_it_is() {
    let (saved, _, block) = calibration(3.0e6);
    let (other, child, _) = calibration(3.1e6);
    let text = on_fixture(&format!(
        "overlay \"smooth\" {{\n    alias \"Smooth PEI Plate\"\n    eddy-probe \"eddy\" {{ calibration; }}\n}}\noverlay \"rough\" {{\n    eddy-probe \"eddy\" {{\n{child}\n    }}\n}}"
    ));
    let f = write(
        "applied",
        &[
            ("p.kdl", &text),
            ("p.saved-data.kdl", &format!("format-version 1\n{block}")),
        ],
    );
    let c = PrinterConfig::load(&f, &opts()).unwrap();
    assert!(of_overlays(&c).is_empty(), "{:?}", c.warnings);
    let names: Vec<_> = c.overlays.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, ["smooth", "rough"]);
    assert_eq!(c.overlay("smooth pei plate").unwrap().name, "smooth");
    assert_eq!(c.overlay(" smooth ").unwrap().name, "smooth");
    assert_eq!(c.overlays[0].origin.line, 3);
    assert_eq!(probe(&c).calibration.as_ref(), Some(&saved));
    // Not calibrated: exactly the state without any calibration.
    let s = c.with_overlays(&["SMOOTH"]).unwrap();
    assert_eq!(probe(&s).calibration, None);
    assert_eq!(
        probe(&s).calibration_problem,
        Some(CalibrationProblem::Missing)
    );
    // The last one wins, a calibration also over `calibration` without a
    // block.
    let r = c.with_overlays(&["smooth", "rough"]).unwrap();
    assert_eq!(probe(&r).calibration.as_ref(), Some(&other));
    assert_eq!(probe(&r).calibration_problem, None);
    let s = c.with_overlays(&["rough", "smooth"]).unwrap();
    assert_eq!(probe(&s).calibration, None);
    // Given twice: the last place counts.
    let r = c
        .with_overlays(&["rough", "Smooth PEI plate", "rough"])
        .unwrap();
    assert_eq!(probe(&r).calibration.as_ref(), Some(&other));
    // Always from the base, also when asked of a config with overlays.
    let back = r.with_overlays(&[]).unwrap();
    assert_eq!(words(&format!("{back:?}")), words(&format!("{c:?}")));
    assert_eq!(probe(&c).calibration.as_ref(), Some(&saved));
    // The base is not read again.
    std::fs::write(&f, "broken {").unwrap();
    assert!(c.with_overlays(&["smooth"]).is_ok());
}

#[test]
fn an_unknown_name_gets_a_suggestion() {
    let c = load("unknown", "overlay \"plate-smooth\" { alias \"PEI\"; }").unwrap();
    let e = c.with_overlays(&["Plate-Smoth"]).unwrap_err().to_string();
    assert!(e.contains("no overlay is called `Plate-Smoth`"), "{e}");
    assert!(e.contains("did you mean `plate-smooth`?"), "{e}");
    let c = load("unknown-none", "").unwrap();
    let e = c.with_overlays(&["x"]).unwrap_err().to_string();
    assert!(e.contains("the config has no overlays"), "{e}");
}

/// A `calibration` without a block in the config itself is a probe without
/// a calibration; one with a block and values missing stays an error.
#[test]
fn a_calibration_without_a_block_is_none() {
    let plain = load("cal-none", "").unwrap();
    let c = load("cal-blockless", "eddy-probe \"eddy\" { calibration; }").unwrap();
    assert_eq!(probe(&c).calibration, probe(&plain).calibration);
    assert_eq!(
        probe(&c).calibration_problem,
        probe(&plain).calibration_problem
    );
    for (test, text) in [
        ("cal-empty", "eddy-probe \"eddy\" { calibration {}; }"),
        (
            "cal-part",
            "eddy-probe \"eddy\" { calibration { rms 1; }; }",
        ),
    ] {
        let e = errors(test, text);
        assert!(e[0].message.contains("incomplete eddy probe"), "{e:?}");
        let e = errors(test, &format!("overlay \"a\" {{ {text} }}"));
        assert!(
            e[0].message
                .starts_with("overlay `a`: incomplete eddy probe"),
            "{e:?}"
        );
        assert_eq!(e[0].location.unwrap().0, 3);
    }
}

/// The blocks of one overlay stay apart: a `depends-on` that does not hold
/// takes out its own block, and is checked when the overlay applies. The
/// last block with a calibration decides, also when it is skipped.
#[test]
fn blocks_of_one_overlay_are_applied_one_after_another() {
    let (_, child, saved) = calibration(3.0e6);
    let stale = saved.replace("drive-current ", "drive-current 1");
    assert_ne!(stale, saved);
    let base = format!(
        "format-version 1\ninclude \"{FIXTURE}\"\noverlay \"a\" {{\n    eddy-probe \"eddy\" {{\n{child}\n    }}\n}}\n"
    );
    let top = format!("format-version 1\ninclude \"base.kdl\"\noverlay \"a\" {{\n{stale}}}\n");
    let f = write("blocks", &[("p.kdl", &top), ("base.kdl", &base)]);
    let c = PrinterConfig::load(&f, &opts()).unwrap();
    assert_eq!(c.overlays.len(), 1);
    // The skipped block is a warning at its line, naming the overlay.
    let w = of_overlays(&c);
    assert_eq!(w.len(), 1, "{w:?}");
    let w = w[0];
    assert!(w.message.starts_with("overlay `a`: skipped this"), "{w:?}");
    assert!(w.file.ends_with("p.kdl"), "{w:?}");
    let a = c.with_overlays(&["a"]).unwrap();
    assert_eq!(probe(&a).calibration, None);
    assert_eq!(of_overlays(&a), [w]);
    assert_eq!(a.warnings.len(), c.warnings.len());
    // The other way round, the block that holds comes last.
    let top = format!("format-version 1\ninclude \"base.kdl\"\noverlay \"a\" {{\n{saved}}}\n");
    let base = base.replace(&child, "calibration");
    let f = write("blocks2", &[("p.kdl", &top), ("base.kdl", &base)]);
    let a = PrinterConfig::load(&f, &opts()).unwrap();
    let a = a.with_overlays(&["a"]).unwrap();
    assert!(probe(&a).calibration.is_some());
    // `remove` takes out every block of the name.
    let top = "format-version 1\ninclude \"base.kdl\"\nremove overlay \"a\"\n";
    let f = write("blocks3", &[("p.kdl", top), ("base.kdl", &base)]);
    assert!(
        PrinterConfig::load(&f, &opts())
            .unwrap()
            .overlays
            .is_empty()
    );
}

/// The fixture with `text` after it and `saved` as its saved data.
fn load_saved(test: &str, text: &str, saved: &str) -> Result<PrinterConfig, Error> {
    let saved = format!("format-version 1\n{saved}");
    let files = [
        ("p.kdl", on_fixture(text)),
        ("p.saved-data.kdl", saved.clone()),
    ];
    PrinterConfig::load(
        write(test, &files.each_ref().map(|(n, t)| (*n, t.as_str()))),
        &opts(),
    )
}

/// A skipped calibration of an overlay leaves none, not the one below it,
/// which is another plate's; wherever its `depends-on` stands.
#[test]
fn a_skipped_calibration_leaves_none() {
    let (below, _, saved) = calibration(3.0e6);
    let (fits, child, fitting) = calibration(3.1e6);
    let stale = fitting.replace("drive-current ", "drive-current 1");
    let nested = child.replace(
        "calibration {",
        "calibration {\n depends-on heater \"nope\"",
    );
    let text = format!(
        "overlay \"block\" {{\n{stale}}}
overlay \"nested\" {{ eddy-probe \"eddy\" {{\n{nested}\n}}; }}
overlay \"none\" {{ eddy-probe \"eddy\" {{ depends-on heater \"nope\"; calibration; }}; }}
overlay \"other\" {{ eddy-probe \"eddy\" {{ depends-on heater \"nope\"; }}; }}
overlay \"fits\" {{\n{fitting}}}"
    );
    let c = load_saved("skipped", &text, &saved).unwrap();
    assert_eq!(probe(&c).calibration.as_ref(), Some(&below));
    let eff = |picks: &[&str]| {
        let text = PrinterConfig::effective_with(&c.file, &opts(), picks).unwrap();
        let f = c.file.with_file_name("eff.kdl");
        std::fs::write(&f, text).unwrap();
        probe(&PrinterConfig::load(&f, &opts()).unwrap())
            .calibration
            .clone()
    };
    for name in ["block", "nested", "none"] {
        let o = c.with_overlays(&[name]).unwrap();
        assert_eq!(probe(&o).calibration, None, "{name}");
        assert_eq!(
            probe(&o).calibration_problem,
            Some(CalibrationProblem::Missing)
        );
        let w = of_overlays(&o);
        assert_eq!(w.len(), 1, "{name}: {w:?}");
        assert!(w[0].message.contains("skipped this"), "{w:?}");
        assert!(
            w[0].message.ends_with("; the probe is not calibrated"),
            "{w:?}"
        );
        assert_eq!(eff(&[name]), None, "{name}");
        // In order: one that fits counts after it, not before it.
        let o = c.with_overlays(&[name, "fits"]).unwrap();
        assert_eq!(probe(&o).calibration.as_ref(), Some(&fits), "{name}");
        assert_eq!(eff(&[name, "fits"]).as_ref(), Some(&fits), "{name}");
        let o = c.with_overlays(&["fits", name]).unwrap();
        assert_eq!(probe(&o).calibration, None, "{name}");
    }
    // A skipped block without a calibration takes nothing out.
    let o = c.with_overlays(&["other"]).unwrap();
    assert_eq!(probe(&o).calibration.as_ref(), Some(&below));
    assert!(!of_overlays(&o)[0].message.contains("not calibrated"));
    // In an ordinary layer (the saved data) the result stays as it was.
    let c = load_saved(
        "skipped-layer",
        &format!("eddy-probe \"eddy\" {{\n{child}\n}}"),
        &stale,
    )
    .unwrap();
    assert_eq!(probe(&c).calibration.as_ref(), Some(&fits));
    assert!(
        !c.warnings
            .iter()
            .any(|w| w.message.contains("not calibrated"))
    );
}

/// A calibration replaces the one below it whole, in every layer: a part of
/// one is an error also over a calibrated probe.
#[test]
fn a_calibration_replaces_whole() {
    let (_, child, saved) = calibration(3.0e6);
    let (other, other_child, _) = calibration(3.1e6);
    let probe_with = |c: &str| format!("eddy-probe \"eddy\" {{\n{c}\n}}\n");
    for part in [
        "calibration {}",
        "calibration { rms 1; }",
        "calibration { frequency-range 1 9e9; coefficients 0 1 0 0 0 0 0 0 0 0; }",
    ] {
        let text = format!("overlay \"a\" {{\n{}}}", probe_with(part));
        let e = load_saved("whole", &text, &saved).unwrap_err().0;
        let want = "overlay `a`: incomplete eddy probe calibration";
        assert!(e[0].message.starts_with(want), "{part}: {e:?}");
        assert_eq!(e[0].location.unwrap().0, 5, "{part}: {e:?}");
        // The saved data over the config.
        let e = load_saved("whole", &probe_with(&child), &probe_with(part));
        let e = e.unwrap_err().0;
        assert!(e[0].message.starts_with("incomplete"), "{part}: {e:?}");
        assert!(e[0].file.ends_with("p.saved-data.kdl"), "{part}: {e:?}");
    }
    let c = load_saved("whole", &probe_with(&child), &probe_with(&other_child)).unwrap();
    assert_eq!(probe(&c).calibration.as_ref(), Some(&other));
    let c = load_saved("whole", &probe_with(&child), &probe_with("calibration")).unwrap();
    assert_eq!(probe(&c).calibration, None);
}

/// An overlay does not change which of the config's own values counts as
/// written last: a warning keeps its place and comes once.
#[test]
fn an_overlay_keeps_the_places_of_the_config() {
    let fixture = std::fs::read_to_string(root().join("configs/printers").join(FIXTURE)).unwrap();
    let hotend = &fixture[fixture.find("\nheater \"hotend\"").unwrap()..];
    let sensor = hotend
        .lines()
        .map(|l| l.split("//").next().unwrap().trim())
        .find(|l| l.starts_with("sensor-type"))
        .unwrap();
    let a = format!(
        "format-version 1\ninclude \"{FIXTURE}\"\nheater \"hotend\" {{ {sensor}; }}\noverlay \"a\" {{ eddy-probe \"eddy\" {{ calibration; }}; }}\n"
    );
    let f = write(
        "places",
        &[
            (
                "p.kdl",
                "format-version 1\ninclude \"a.kdl\"\ninclude \"b.kdl\"\n",
            ),
            ("a.kdl", &a),
            (
                "b.kdl",
                "format-version 1\nheater \"hotend\" { max-temp 276; }\n",
            ),
        ],
    );
    let c = PrinterConfig::load(&f, &opts()).unwrap();
    let of = |c: &PrinterConfig| -> Vec<Diagnostic> {
        let hotend = |w: &&Diagnostic| w.message.contains("hotend");
        c.warnings.iter().filter(hotend).cloned().collect()
    };
    let w = of(&c);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].file.ends_with("b.kdl"), "{w:?}");
    assert_eq!(of(&c.with_overlays(&["a"]).unwrap()), w);
}

/// A calibration made with other settings is named by its own place.
#[test]
fn a_mismatched_calibration_is_named_by_its_place() {
    let (_, child, _) = calibration(3.0e6);
    let other = child.replace("drive-current=15", "drive-current=16");
    assert_ne!(other, child);
    let text = format!("overlay \"a\" {{ eddy-probe \"eddy\" {{\n{other}\n}}; }}");
    let c = load("mismatch", &text).unwrap();
    let w = of_overlays(&c);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].message.contains("p.kdl:4:5 was made with"), "{w:?}");
    assert!(w[0].file.ends_with("p.kdl"), "{w:?}");
    assert_eq!(w[0].location, Some((4, 5)));
    let a = c.with_overlays(&["a"]).unwrap();
    let Some(CalibrationProblem::Mismatch { origin, .. }) = &probe(&a).calibration_problem else {
        panic!("{:?}", probe(&a).calibration_problem);
    };
    assert_eq!(origin.line, 4);
}

#[test]
fn names_are_checked() {
    for (test, text, want, line) in [
        (
            "n-case",
            "overlay \"a\"\noverlay \"A\"",
            "is taken already: overlay `a` at ",
            4,
        ),
        (
            "n-alias",
            "overlay \"a\" { alias \"x\"; }\noverlay \"b\" { alias \"X\"; }",
            "is taken already: alias of overlay `a` at ",
            4,
        ),
        (
            "n-own",
            "overlay \"a\" { alias \"A\"; }",
            "is taken already: overlay `a`",
            3,
        ),
        (
            "n-same-alias",
            "overlay \"a\" { alias \"x\"; }\noverlay \"a\" { alias \"x\"; }",
            "is taken already: alias of overlay `a`",
            4,
        ),
        (
            "n-reserved",
            "overlay \"Saved-Data\"",
            "reserved for the saved data",
            3,
        ),
        (
            "n-reserved2",
            "overlay \"a\" { alias \"saved-data\"; }",
            "reserved",
            3,
        ),
        ("n-empty", "overlay \" \"", "invalid name", 3),
        ("n-space", "overlay \"a \"", "invalid name", 3),
        (
            "n-space2",
            "overlay \"a\" { alias \" b\"; }",
            "invalid name",
            3,
        ),
        ("n-star", "overlay \"plate-*\"", "invalid name", 3),
        ("n-control", "overlay \"a\\tb\"", "invalid name", 3),
        ("n-none", "overlay { }", "the overlay's name", 3),
        (
            "n-prop",
            "overlay \"a\" type=\"plate\"",
            "unknown property `type`",
            3,
        ),
        ("n-args", "overlay \"a\" \"b\"", "takes 1 argument", 3),
    ] {
        let e = errors(test, text);
        assert_eq!(e.len(), 1, "{test}: {e:?}");
        assert!(e[0].message.contains(want), "{test}: {e:?}");
        assert_eq!(e[0].location.unwrap().0, line, "{test}: {e:?}");
    }
    let many = |n: usize| -> String { (0..n).map(|i| format!("overlay \"o{i}\"\n")).collect() };
    let most = overlay::MAX_OVERLAYS;
    assert_eq!(load("n-most", &many(most)).unwrap().overlays.len(), most);
    let e = errors("n-many", &many(most + 2));
    assert_eq!(e.len(), 1, "{e:?}");
    assert!(e[0].message.contains("more than 64 overlays"), "{e:?}");
    // The other place is named with its file and line.
    let e = errors("n-place", "overlay \"a\"\noverlay \"A\"");
    assert!(e[0].message.contains("p.kdl:3:1"), "{e:?}");
}

/// Whatever is not marked overridable is an error at its line, however it
/// is written.
#[test]
fn only_overridable_settings() {
    let cannot = "an overlay cannot set ";
    for (test, inner, want) in [
        (
            "o-child",
            "eddy-probe \"eddy\" { drive-current 3; }",
            "`drive-current` of `eddy-probe \"eddy\"`",
        ),
        (
            "o-prop",
            "eddy-probe \"eddy\" bus=\"x\"",
            "`bus=` of `eddy-probe \"eddy\"`",
        ),
        (
            "o-prop2",
            "eddy-probe \"eddy\" bus=\"x\" { calibration; }",
            "`bus=` of",
        ),
        ("o-arg", "eddy-probe \"eddy\" 3", "`3` of `eddy-probe"),
        (
            "o-block",
            "eddy-probe \"eddy\" { calibrate { speed 1; }; }",
            "`calibrate` of",
        ),
        (
            "o-empty",
            "eddy-probe \"eddy\" { calibrate {}; }",
            "`calibrate` of",
        ),
        (
            "o-typo",
            "eddy-probe \"eddy\" { calibraton; }",
            "`calibraton` of",
        ),
        ("o-node", "heater \"hotend\" { max-temp 400; }", "`heater`"),
        (
            "o-macro",
            "gcode-macro \"M\" { gcode \"G28\"; }",
            "`gcode-macro`",
        ),
        ("o-include", "include \"x.kdl\"", "`include`"),
        ("o-nested", "overlay \"b\"", "`overlay`"),
        (
            "o-depends",
            "heater \"hotend\" { depends-on heater \"nope\"; max-temp 400; }",
            "`heater`",
        ),
    ] {
        let e = errors(test, &format!("overlay \"a\" {{\n    {inner}\n}}"));
        assert_eq!(e.len(), 1, "{test}: {e:?}");
        let m = &e[0].message;
        assert!(
            m.contains(&format!("overlay `a`: {cannot}{want}")),
            "{test}: {m}"
        );
        assert_eq!(e[0].location.unwrap().0, 4, "{test}: {e:?}");
        assert!(
            e[0].help
                .as_ref()
                .unwrap()
                .contains("`eddy-probe calibration`")
        );
    }
    for (test, inner, want) in [
        (
            "o-absent",
            "eddy-probe \"edy\" { calibration; }",
            "the config has no `eddy-probe \"edy\"`",
        ),
        (
            "o-unnamed",
            "eddy-probe { calibration; }",
            "`eddy-probe` needs its name",
        ),
        (
            "o-remove",
            "remove eddy-probe \"eddy\"",
            "`remove` in an overlay",
        ),
        (
            "o-remove2",
            "eddy-probe \"eddy\" { remove calibration; }",
            "`remove` in an overlay",
        ),
        (
            "o-remove3",
            "eddy-probe \"eddy\" { calibration { remove rms; }; }",
            "`remove` in an overlay",
        ),
        (
            "o-type-alias",
            "(x)alias \"b\"",
            "type annotations are not used",
        ),
        (
            "o-type-key",
            "eddy-probe (x)\"eddy\" { calibration; }",
            "type annotations are not used",
        ),
        (
            "o-guard",
            "depends-on eddy-probe \"eddy\"",
            "`depends-on` outside a node",
        ),
    ] {
        let e = errors(test, &format!("overlay \"a\" {{\n    {inner}\n}}"));
        assert_eq!(e.len(), 1, "{test}: {e:?}");
        assert!(e[0].message.contains(want), "{test}: {e:?}");
        assert_eq!(e[0].location.unwrap().0, 4, "{test}: {e:?}");
    }
}

/// Overlays belong in the config: the saved data takes none.
#[test]
fn saved_data_takes_no_overlay() {
    for line in ["overlay \"a\"", "remove overlay \"a\""] {
        let f = write(
            "in-saved",
            &[
                ("p.kdl", &on_fixture("overlay \"a\"")),
                ("p.saved-data.kdl", &format!("format-version 1\n{line}\n")),
            ],
        );
        let e = PrinterConfig::load(&f, &opts()).unwrap_err().to_string();
        assert!(e.contains("the saved data takes no `overlay`"), "{e}");
        assert!(e.contains("p.saved-data.kdl:2"), "{e}");
    }
}

/// The firmware's view and every build hash are the same with overlays.
#[test]
fn firmware_ignores_overlays() {
    let (_, child, _) = calibration(3.1e6);
    let overlay = format!("overlay \"a\" {{ eddy-probe \"eddy\" {{\n{child}\n}}\n}}");
    // Not even its content is checked.
    let wrong = "overlay \"a\" { heater \"hotend\" { max-temp 9; }; }";
    let f = |text: &str| write("firmware", &[("p.kdl", &on_fixture(text))]);
    let view = |text: &str| {
        let v = PrinterConfig::load_firmware(f(text), &opts()).unwrap();
        words(&format!("{v:?}"))
    };
    let want = view("");
    assert_eq!(view(&overlay), want);
    assert_eq!(view(wrong), want);
    let hashes = |text: &str| {
        let c = PrinterConfig::load(f(text), &opts()).unwrap();
        (0..c.devices.len())
            .map(|i| c.expected_build(i).hash)
            .collect::<Vec<_>>()
    };
    assert_eq!(hashes(&overlay), hashes(""));
    let base = "format-version 1\ndevice \"main\" board=\"btt-skr-mini-e3-v3.0\" { link \"usb\" id=\"a\"; }\n";
    let layers = |second: &str| {
        let l = [
            (PathBuf::from("base"), base.to_string()),
            (PathBuf::from("node"), second.to_string()),
        ];
        let v = PrinterConfig::load_firmware_layers("x.kdl", &l, Some("main"), &opts()).unwrap();
        words(&format!("{v:?}"))
    };
    assert_eq!(layers(wrong), layers("flash-kib 512\nremove flash-kib"));
}

/// `check --effective`: without overlays applied the text keeps their
/// nodes and loads to the same; with some, each value names its line.
#[test]
fn the_effective_text() {
    let (_, _, saved) = calibration(3.1e6);
    let f = write(
        "effective",
        &[(
            "p.kdl",
            &on_fixture(&format!(
                "overlay \"a\" {{\n{saved}}}\noverlay \"b\" {{\n    alias \"Bee\"\n    eddy-probe \"eddy\" {{ calibration; }}\n}}\noverlay \"a\" {{ alias \"Ay\"; }}"
            )),
        )],
    );
    let text = PrinterConfig::effective(&f, &opts()).unwrap();
    assert!(
        text.contains("depends-on \"eddy-probe\" \"eddy\""),
        "{text}"
    );
    let eff = f.with_file_name("eff.kdl");
    std::fs::write(&eff, &text).unwrap();
    let (c, e) = (
        PrinterConfig::load(&f, &opts()).unwrap(),
        PrinterConfig::load(&eff, &opts()).unwrap(),
    );
    let names = |c: &PrinterConfig| -> Vec<_> {
        let of = |o: &overlay::OverlayConfig| (o.name.clone(), o.aliases.clone());
        c.overlays.iter().map(of).collect()
    };
    assert_eq!(names(&c), names(&e));
    for pick in [&[][..], &["a"], &["b"], &["b", "a"]] {
        let of = |c: &PrinterConfig| probe(&c.with_overlays(pick).unwrap()).calibration.clone();
        assert_eq!(of(&c), of(&e), "{pick:?}");
        assert_eq!(of(&c).is_some(), pick.ends_with(&["a"]));
    }
    let text = PrinterConfig::effective_with(&f, &opts(), &["ay", "bee"]).unwrap();
    let line = on_fixture(&format!("overlay \"a\" {{\n{saved}}}"))
        .lines()
        .count()
        + 3;
    assert!(
        text.contains(&format!("calibration  // p.kdl:{line}\n")),
        "{text}"
    );
    assert!(
        text.contains("then the overlays \"a\", \"b\", in this order;"),
        "{text}"
    );
    assert!(!text.contains("\noverlay "), "{text}");
    let e = PrinterConfig::effective_with(&f, &opts(), &["c"]).unwrap_err();
    assert!(e.to_string().contains("no overlay is called `c`"), "{e}");
}
