// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Test config mode: a test config's
//! plan is the plan of its `same as:` command; no cargo is run.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use kiseki_fwbuild::plan::{self, Plan, Where};
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    std::fs::canonicalize(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

fn at() -> Where {
    Where {
        repo: repo(),
        cwd: repo(),
        target_dir: None,
    }
}

/// The subcommands; a test line without one is a `build`.
const SUBCOMMANDS: [&str; 6] = [
    "build",
    "flash",
    "debug-run",
    "plan",
    "clippy",
    "options-file",
];

fn plan_argv(v: &[String]) -> Result<Plan, String> {
    let mut v = v.to_vec();
    if !v.first().is_some_and(|w| SUBCOMMANDS.contains(&w.as_str())) {
        v.insert(0, "build".into());
    }
    plan::plan(&common::parse(&v)?, &at())
}

fn plan_line(line: &str) -> Result<Plan, String> {
    plan_argv(&shell_split(line))
}

/// Split a shell line of plain words and single-quoted parts (what
/// `same as:` writes).
fn shell_split(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut word = false;
    let mut quoted = false;
    for c in line.chars() {
        match c {
            '\'' => {
                quoted = !quoted;
                word = true;
            }
            ' ' if !quoted => {
                if word {
                    out.push(std::mem::take(&mut cur));
                }
                word = false;
            }
            c => {
                cur.push(c);
                word = true;
            }
        }
    }
    assert!(!quoted, "unbalanced quotes in {line}");
    if word {
        out.push(cur);
    }
    out
}

/// The plan of the `same as:` line, run from the repository root.
fn same_as(p: &Plan) -> Plan {
    let t = p.test.as_ref().expect("a test config plan");
    let argv = shell_split(&t.same_as);
    assert_eq!(&argv[..3], ["cargo", "fw", "build"], "{}", t.same_as);
    plan_argv(&argv[2..]).unwrap_or_else(|e| panic!("`{}` does not plan: {e}", t.same_as))
}

/// Write `text` as `fw/...`-like test config `name` in a directory of its
/// own; returns its path.
fn write(test: &str, name: &str, text: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("testcfg-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, text).unwrap();
    p
}

/// The plan of a test config file; `extra` may start with the subcommand.
fn plan_file(p: &Path, extra: &str) -> Result<Plan, String> {
    match extra.split_once(' ').map_or(extra, |(w, _)| w) {
        w if SUBCOMMANDS.contains(&w) => plan_line(&format!(
            "{w} {} {}",
            p.display(),
            extra[w.len()..].trim_start()
        )),
        _ => plan_line(&format!("{} {extra}", p.display())),
    }
}

#[test]
fn a_board_mode_test_config_is_its_same_as_command() {
    let f = write(
        "board",
        "t.kdl",
        "// EBB36 with the probe bus and the accelerometer\n\
         test-build board=\"btt-ebb36-v1.2\" {\n    tick-code\n    clippy\n}\n\
         i2c-bus \"probe\" scl=\"main:I2C.3\" sda=\"main:I2C.4\"\n\
         spi-bus \"accel\" from=\"main:SPI2-BUS\"\n\
         accelerometer \"a\" from=\"main:ADXL345\" bus=\"accel\"\n",
    );
    let p = plan_file(&f, "").unwrap();
    let t = p.test.clone().unwrap();
    assert_eq!(t.checks(), "clippy tick-code");
    assert!(
        t.same_as
            .starts_with("cargo fw build --board btt-ebb36-v1.2 --config-node 'i2c-bus"),
        "{}",
        t.same_as
    );
    let q = same_as(&p);
    assert_eq!(p.options_text, q.options_text);
    assert_eq!(p.build_hash, q.build_hash);
    assert_eq!(p.cargo_args, q.cargo_args);
    assert!(p.options_text.contains("accelerometer \"ADXL345\""));
    let d = p.describe();
    assert!(d.contains("\ntest:     clippy tick-code\n"), "{d}");
    assert!(
        d.contains("\nsame as:  cargo fw build --board btt-ebb36-v1.2"),
        "{d}"
    );
    // the hash line comes first, then the test lines
    assert!(d.find("hash:").unwrap() < d.find("test:").unwrap());
}

/// Review finding 4: comments inside a multi-line node (`//`, `/* */`) and
/// slashdashed children do not reach the `same as:` line, which parses and
/// plans to the same image.
#[test]
fn same_as_drops_comments_inside_a_node() {
    let f = write(
        "comments",
        "t.kdl",
        "test-build board=\"btt-skr-mini-e3-v3.0\"\n\
         firmware {\n    // timed steps for the bench\n    step-output \"precise-interrupt\" /* inline */\n    \
         /-status-pin \"PA1\"\n}\n\
         neopixel \"led\" output=\"main:Neopixel1\" { count 1; }\n",
    );
    let p = plan_file(&f, "").unwrap();
    let s = p.test.clone().unwrap().same_as;
    assert!(
        !s.contains("//") && !s.contains("/*") && !s.contains("PA1"),
        "{s}"
    );
    assert!(
        s.contains("firmware { step-output \"precise-interrupt\" }"),
        "{s}"
    );
    let q = same_as(&p);
    assert_eq!(p.options_text, q.options_text);
    assert_eq!(p.build_hash, q.build_hash);
    assert!(
        p.options_text.contains("step-output \"precise-interrupt\""),
        "{}",
        p.options_text
    );
}

#[test]
fn features_and_bench_options_carry_over() {
    let f = write(
        "bench",
        "t.kdl",
        "test-build board=\"btt-skr-mini-e3-v3.0\" {\n    features \"bench-stream\"\n    set \"step-mirror\" \"PB5,PB8,PB9\"\n}\nfirmware { step-output \"precise-interrupt\"; }\n",
    );
    let p = plan_file(&f, "").unwrap();
    assert_eq!(p.test.as_ref().unwrap().checks(), "none");
    let q = same_as(&p);
    assert_eq!(p.options_text, q.options_text);
    assert_eq!(p.build_hash, q.build_hash);
    assert!(
        p.cargo_args
            .join(" ")
            .contains("--features stm32g0b1re,bench-stream")
    );
    assert!(p.options_text.contains("step-mirror \"PB5,PB8,PB9\""));
    // a bench option changes the hash
    let plain = plan_line(
        "btt-skr-mini-e3-v3.0 --board --config-node 'firmware { step-output \"precise-interrupt\"; }' --features bench-stream",
    )
    .unwrap();
    assert_ne!(plain.build_hash, p.build_hash);
}

#[test]
fn a_printer_config_test_config_and_its_relative_path() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("testcfg-printer/sub");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // relative to the test config file, not the caller
    let rel = pathdiff(
        &repo().join("configs/printers/trident-manta-ebb36.kdl"),
        &dir,
    );
    let f = dir.join("t.kdl");
    std::fs::write(
        &f,
        format!("test-build config=\"{}\" device=\"tool\"\n", rel.display()),
    )
    .unwrap();
    let p = plan_file(&f, "").unwrap();
    let direct = plan_line("configs/printers/trident-manta-ebb36.kdl --device tool").unwrap();
    assert_eq!(p.build_hash, direct.build_hash);
    assert_eq!(p.options_text, direct.options_text);
    assert_eq!(p.copy_name, direct.copy_name);
    let q = same_as(&p);
    assert_eq!(p.build_hash, q.build_hash);
    // a printer config is no test config: no test lines
    assert!(direct.test.is_none());
    assert!(!direct.describe().contains("same as:"));
}

/// `to` relative to `from` (both absolute).
fn pathdiff(to: &Path, from: &Path) -> PathBuf {
    let from = std::fs::canonicalize(from).unwrap();
    let common = from
        .ancestors()
        .find(|a| to.starts_with(a))
        .unwrap()
        .to_path_buf();
    let mut p = PathBuf::new();
    for _ in from.strip_prefix(&common).unwrap().components() {
        p.push("..");
    }
    p.join(to.strip_prefix(&common).unwrap())
}

#[test]
fn a_board_by_path_is_relative_to_the_file() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("testcfg-boardpath");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("boards")).unwrap();
    std::fs::copy(
        repo().join("configs/boards/btt-skr-mini-e3-v3.0.board.kdl"),
        dir.join("boards/btt-skr-mini-e3-v3.0.board.kdl"),
    )
    .unwrap();
    std::fs::write(
        dir.join("t.kdl"),
        "test-build board=\"boards/btt-skr-mini-e3-v3.0.board.kdl\"\n",
    )
    .unwrap();
    let p = plan_file(&dir.join("t.kdl"), "").unwrap();
    assert!(
        p.board_file
            .ends_with("boards/btt-skr-mini-e3-v3.0.board.kdl")
    );
    // the copied board hashes as the original (content, not path)
    let orig = plan_line("btt-skr-mini-e3-v3.0 --board").unwrap();
    assert_eq!(p.build_hash, orig.build_hash);
    assert_eq!(same_as(&p).build_hash, p.build_hash);
    // a missing board names the resolved path
    std::fs::write(
        dir.join("u.kdl"),
        "test-build board=\"boards/none.board.kdl\"\n",
    )
    .unwrap();
    let e = plan_file(&dir.join("u.kdl"), "").unwrap_err();
    assert!(e.contains("testcfg-boardpath/boards/none.board.kdl"), "{e}");
}

#[test]
fn flags_the_file_names_itself_are_refused() {
    let f = write(
        "flags",
        "t.kdl",
        "test-build board=\"btt-skr-mini-e3-v3.0\"\n",
    );
    for extra in [
        "--set step-mirror=PB5",
        "--features bench-stream",
        "--board-dir /tmp",
        "--include-dir /tmp",
        "--device main",
    ] {
        let e = plan_file(&f, extra).unwrap_err();
        assert!(
            e.contains("is a test config: it names its board"),
            "{extra}: {e}"
        );
    }
    // clippy and out are the caller's
    let p = plan_file(&f, "clippy").unwrap();
    assert_eq!(p.cargo_args[0], "clippy");
    let p = plan_file(&f, "--out /tmp/x").unwrap();
    assert_eq!(p.cargo_args[0], "build");
}

#[test]
fn node_errors_name_the_test_config_line() {
    let f = write(
        "nodes",
        "t.kdl",
        "test-build board=\"btt-skr-mini-e3-v3.0\"\n\nfirmware { step-output \"precise-interrupt\"; }\nfirmware { watchdog #false; }\n",
    );
    // two `firmware` nodes merge (K-863)
    let p = plan_file(&f, "").unwrap();
    assert!(
        p.options_text.contains("step-output \"precise-interrupt\"")
            && p.options_text.contains("watchdog \"off\""),
        "{}",
        p.options_text
    );
    let f = write(
        "nodes2",
        "t.kdl",
        "test-build board=\"btt-skr-mini-e3-v3.0\"\n\ndevice \"x\" board=\"b\"\n",
    );
    let e = plan_file(&f, "").unwrap_err();
    assert!(e.contains("t.kdl:3:1: `device` is not taken"), "{e}");
    let f = write(
        "nodes3",
        "t.kdl",
        "test-build board=\"btt-skr-mini-e3-v3.0\"\nspi-bus \"s\" from=\"main:NOPE\"\n",
    );
    let e = plan_file(&f, "").unwrap_err();
    assert!(e.contains("t.kdl:2:"), "{e}");
}

#[test]
fn tick_code_is_for_g0_and_f1_images() {
    let f = write(
        "tick",
        "t.kdl",
        "test-build board=\"btt-manta-m8p-v2.0\" { tick-code; }\n",
    );
    let e = plan_file(&f, "").unwrap_err();
    assert!(
        e.contains("the tick code guard covers the STM32G0 and STM32F1"),
        "{e}"
    );
    let f = write(
        "tick2",
        "t.kdl",
        "test-build board=\"sovol-zero-toolhead\" { tick-code; }\n",
    );
    assert!(plan_file(&f, "").unwrap().test.unwrap().tick_code);
}

#[test]
fn opt_level_goes_to_cargo_as_a_profile_config() {
    let p = plan_line("btt-ebb36-v1.2 --board --set opt-level=z").unwrap();
    let a = p.cargo_args.join(" ");
    assert!(
        a.contains("--config profile.release-small.opt-level=\"z\""),
        "{a}"
    );
    let p = plan_line("btt-skr-mini-e3-v3.0 --board --set opt-level=2").unwrap();
    assert!(
        p.cargo_args
            .join(" ")
            .contains("--config profile.release.opt-level=2")
    );
    let p = plan_line("btt-skr-mini-e3-v3.0 --board").unwrap();
    assert!(!p.cargo_args.contains(&"--config".to_string()));
    let e = plan_line("btt-skr-mini-e3-v3.0 --board --set opt-level=3").unwrap_err();
    assert!(e.contains("expected 2, s or z"), "{e}");
}

#[test]
fn a_printer_config_that_is_not_a_test_config_is_unchanged() {
    let a = plan_line("configs/printers/ender3-skr-mini-eddy.kdl --device main");
    let b = plan_line("plan configs/printers/ender3-skr-mini-eddy.kdl --device main");
    assert_eq!(a.unwrap().build_hash, b.unwrap().build_hash);
}

/// Every test config: `(name, path)`, the normal set then the full set.
fn test_configs() -> Vec<(String, PathBuf)> {
    let mut v = Vec::new();
    for d in ["fw/test-configs", "fw/test-configs/full"] {
        let mut set: Vec<(String, PathBuf)> = std::fs::read_dir(repo().join(d))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "kdl"))
            .map(|p| (p.file_stem().unwrap().to_string_lossy().into_owned(), p))
            .collect();
        set.sort();
        v.extend(set);
    }
    v
}

/// Every file in `fw/test-configs/` (normal and full) plans to the options,
/// build hash and cargo command of its `same as:` line, and its `test:`
/// checks are what the header says (section 12).
#[test]
fn every_test_config_is_its_same_as_command() {
    let all = test_configs();
    let mut names: Vec<&str> = all.iter().map(|(n, _)| n.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), all.len(), "a name is in both sets");
    for (name, f) in &all {
        assert!(
            name.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "{name}: file names are [a-z0-9-]+.kdl"
        );
        let p = plan_file(f, "").unwrap_or_else(|e| panic!("{name}: {e}"));
        let c = plan_file(f, "clippy").unwrap();
        assert_eq!(c.cargo_args[0], "clippy", "{name}");
        // The precise-pio printer image's switch is a test config's only:
        // `cargo fw` refuses it as `--features`, so that config's `same
        // as:` line is refused, by design, while the option is closed for
        // printer configs.
        let t = p.test.as_ref().expect("a test config plan");
        if t.same_as.contains("--features precise-pio-preview") {
            let e = plan_argv(&shell_split(&t.same_as)[2..]).unwrap_err();
            assert!(e.contains("a test config's switch"), "{name}: {e}");
            continue;
        }
        let q = same_as(&p);
        assert_eq!(p.options_text, q.options_text, "{name}");
        assert_eq!(p.build_hash, q.build_hash, "{name}");
        assert_eq!(p.cargo_args, q.cargo_args, "{name}");
    }
}

/// The fixture boards are self-contained (proposal section 8, decision
/// 7): each loads with only its own directory searched, so `build.rs`,
/// the tool and the config loader find no base elsewhere.
#[test]
fn fixture_boards_are_self_contained() {
    let dir = repo().join("fw/test-configs/boards");
    let mut n = 0;
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        let p = e.path();
        if !p.to_string_lossy().ends_with(kiseki_board::FILE_SUFFIX) {
            continue;
        }
        n += 1;
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(
            !text.lines().any(|l| l.trim_start().starts_with("based-on")),
            "{}: a fixture board names no base: copy the base or add the search path",
            p.display()
        );
        kiseki_board::Board::load_with_search_path(&p, std::slice::from_ref(&dir))
            .unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    }
    assert!(n >= 2);
}

/// `fw/rust-analyzer.toml` and `fw/rust-analyzer.options.kdl` are the view
/// of the test config the toml's comment names (proposal section 9): the
/// options text, the target, the chip feature and `DEFMT_LOG`.
#[test]
fn rust_analyzer_view_is_current() {
    let toml = std::fs::read_to_string(repo().join("fw/rust-analyzer.toml")).unwrap();
    let name = toml
        .lines()
        .find_map(|l| {
            l.strip_prefix("# Firmware view for rust-analyzer: the image of ")
                .and_then(|r| r.strip_suffix('.'))
        })
        .expect("the toml names its test config");
    let regen = format!(
        "regenerate: cargo fw options-file fw/rust-analyzer.options.kdl --test-config fw/{name}, and fix fw/rust-analyzer.toml"
    );
    assert!(
        toml.contains(&format!(
            "cargo fw options-file fw/rust-analyzer.options.kdl --test-config fw/{name}"
        )),
        "the regenerate line names fw/{name}"
    );
    let p = plan_file(&repo().join("fw").join(name), "").unwrap();
    let golden = std::fs::read_to_string(repo().join("fw/rust-analyzer.options.kdl")).unwrap();
    assert_eq!(golden, p.options_text, "{regen}");
    let feature = p.target.build_feature();
    for want in [
        format!("target = \"{}\"", p.target.target()),
        format!("features = [\"{feature}\"]"),
        format!(
            "extraEnv = {{ KISEKI_FW_BUILD_OPTIONS = \"rust-analyzer.options.kdl\", DEFMT_LOG = \"{}\" }}",
            p.defmt_log()
        ),
        format!(
            "\"-p\", \"{}\", \"-p\", \"kiseki-fw-support\", \"--message-format=json\", \"--target\", \"{}\", \"--features\", \"{feature}\"]",
            p.target.crate_name(),
            p.target.target()
        ),
    ] {
        assert!(
            toml.contains(&want),
            "fw/rust-analyzer.toml lacks `{want}`; {regen}"
        );
    }
    // no machine paths in the checked-in options
    assert!(!golden.contains('/'), "{golden}");
}

#[test]
fn run_and_options_file_flags() {
    let ok = |l: &str| common::parse(&shell_split(l)).unwrap_or_else(|e| panic!("{l}: {e}"));
    let err = |l: &str| common::parse(&shell_split(l)).unwrap_err();
    let a = ok("debug-run fw/test-configs/skr.kdl --probe 1366:0101 --force-release");
    let f = a.flash.unwrap();
    assert!(f.run && f.force_release);
    assert!(ok("debug-run x.kdl --elf fw.elf").elf.is_some());
    assert!(!ok("flash x.kdl").flash.unwrap().run);
    assert!(err("build x.kdl --probe 1:2").contains("unexpected argument '--probe'"));
    for extra in ["--dry-run", "--out d", "--elf x.elf"] {
        let e = err(&format!("options-file x.kdl o.kdl {extra}"));
        assert!(e.contains("unexpected argument"), "{extra}: {e}");
    }
    // `debug-run` takes no other flash method (structural, the parser's) ...
    let e = err("debug-run fw/test-configs/skr.kdl --flash-method katapult");
    assert!(e.contains("unexpected argument '--flash-method'"), "{e}");
    // ... and its own refusals come from the flash plan (kiseki-flash)
    let p = plan_line("debug-run fw/test-configs/zero-main-drv-spi.kdl").unwrap();
    let a = common::parse(&shell_split(
        "debug-run fw/test-configs/zero-main-drv-spi.kdl",
    ))
    .unwrap();
    let e = kiseki_fwbuild::flash::plan(&p, a.flash.as_ref().unwrap()).unwrap_err();
    assert!(
        e.message.to_string().contains("outside the flash map"),
        "{e}"
    );
    // Review finding 1: board mode and CAN boards run under the probe
    // (the old run-* runners' images), through --port or --dead-board.
    let flash_plan = |l: &str| {
        let p = plan_line(l).unwrap();
        let a = common::parse(&shell_split(l)).unwrap();
        kiseki_fwbuild::flash::plan(&p, a.flash.as_ref().unwrap())
    };
    for l in [
        "debug-run btt-skr-mini-e3-v3.0 --board",
        "debug-run fw/test-configs/skr.kdl",
        "debug-run btt-ebb36-v1.2 --board",
        "debug-run fw/test-configs/zero-toolhead-lis2dw.kdl",
    ] {
        let e = flash_plan(l).unwrap_err();
        assert!(e.message.to_string().contains("--dead-board"), "{l}: {e}");
        let p = flash_plan(&format!("{l} --dead-board")).unwrap_or_else(|e| panic!("{l}: {e}"));
        assert!(
            p.describe().contains("not looked for on its link"),
            "{l}: {}",
            p.describe()
        );
    }
    let p = flash_plan("debug-run fw/test-configs/skr.kdl --port /dev/ttyACM0").unwrap();
    assert!(p.describe().contains("the Kiseki device on /dev/ttyACM0"));
}

#[test]
fn options_file_text_and_lines() {
    let p = plan_line("fw/test-configs/eddy-usb.kdl").unwrap();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("testcfg-optfile");
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("sub/o.kdl");
    kiseki_fwbuild::run::write_options_to(&p, &path).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), p.options_text);
    let d = p.describe_options_file(&path);
    assert!(d.contains("(written)"), "{d}");
    assert!(d.contains("DEFMT_LOG=info"), "{d}");
    assert!(
        d.contains("cargo:    --target thumbv6m-none-eabi --features rp2040 --profile release"),
        "{d}"
    );
}

/// The test config set's guard (review finding 3; it replaces the one-time
/// migration check of slice 2): every file's resolved options, cargo
/// features, crate, target, profile and build hash, pinned in
/// `tests/test-configs.pinned`. A change of a file, of a board, or of how
/// the tool maps a node to an option shows here as a diff to review. When
/// the change is intended, rewrite the pin and commit it with the change:
/// `KISEKI_PIN_TEST_CONFIGS=write cargo nextest run -p kiseki-fwbuild -E
/// 'test(test_config_options_are_pinned)'`.
#[test]
fn test_config_options_are_pinned() {
    let pin = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/test-configs.pinned");
    let root = repo().display().to_string();
    let mut all = test_configs();
    all.sort();
    let mut text = String::from(
        "# Resolved options of every firmware test config (fw/test-configs/), pinned by\n\
         # kiseki-fwbuild's test_config_options_are_pinned: review a diff here as a\n\
         # change of what check-fw.sh builds. Paths relative to the repository.\n",
    );
    for (name, f) in &all {
        let p = plan_file(f, "").unwrap_or_else(|e| panic!("{name}: {e}"));
        let features: Vec<&str> = p
            .cargo_args
            .windows(2)
            .filter(|w| w[0] == "--features")
            .map(|w| w[1].as_str())
            .collect();
        text.push_str(&format!(
            "\n[{name}] {} {} {} features={} hash={:#018x}\n",
            p.target.crate_name(),
            p.target.target(),
            p.profile,
            features.join(","),
            p.build_hash
        ));
        for l in p.options_text.lines() {
            text.push_str(&format!("    {}\n", l.replace(&format!("{root}/"), "")));
        }
    }
    if std::env::var("KISEKI_PIN_TEST_CONFIGS").as_deref() == Ok("write") {
        std::fs::write(&pin, &text).unwrap();
        return;
    }
    let old = std::fs::read_to_string(&pin).unwrap_or_default();
    if old != text {
        let diff: Vec<String> = text
            .lines()
            .zip(old.lines().chain(std::iter::repeat("<end of file>")))
            .filter(|(n, o)| n != o)
            .take(20)
            .map(|(n, o)| format!("  pinned: {o}\n  now:    {n}"))
            .collect();
        panic!(
            "the test configs' resolved options changed ({} lines now, {} pinned); first differences:\n{}\n\
             If intended, rewrite {} (KISEKI_PIN_TEST_CONFIGS=write, see the test's doc) and review its diff",
            text.lines().count(),
            old.lines().count(),
            diff.join("\n"),
            pin.display()
        );
    }
}

/// A test config is named by `--test-config`: as `--config` it is refused
/// with the flag to use, and as `--test-config` a file that is not one (or
/// is not there) is refused (K-775).
#[test]
fn a_test_config_is_named_by_its_own_flag() {
    let plan = |flag: &str, file: &str| {
        let v: Vec<String> = ["plan", flag, file].iter().map(|s| s.to_string()).collect();
        plan::plan(&kiseki_fwbuild::args::parse(&v)?, &at())
    };
    let e = plan("--config", "fw/test-configs/skr.kdl").unwrap_err();
    assert!(
        e.contains("is a test config: use `--test-config fw/test-configs/skr.kdl`"),
        "{e}"
    );
    assert!(plan("--test-config", "fw/test-configs/skr.kdl").is_ok());
    let e = plan("--test-config", "configs/printers/ender3-skr-mini-eddy.kdl").unwrap_err();
    assert!(
        e.contains("is not a test config") && e.contains("test-build"),
        "{e}"
    );
    let e = plan("--test-config", "fw/test-configs/none.kdl").unwrap_err();
    assert!(e.contains("no test config"), "{e}");
}
