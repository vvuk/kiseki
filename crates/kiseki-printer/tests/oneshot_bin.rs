// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The real `ks-printer` binary as a one-shot (`--sim`, binaries
//! slice 1): exit codes, the `print` alias, `exec` stopping at the first
//! error, nothing listening and nothing left behind with two runs in
//! parallel, and the first and second stop signal. Real processes: every wait
//! is bounded, and a child is killed whatever happens.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(clippy::disallowed_methods)] // real processes in real time

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn config() -> PathBuf {
    root().join("configs/printers/ender3-skr-mini-test-fixture.kdl")
}

static DIRS: AtomicU32 = AtomicU32::new(0);

/// A fresh directory, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        let d = std::env::temp_dir().join(format!(
            "kiseki-printer-bin-{tag}-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    fn entries(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The binary with a private `TMPDIR` and `XDG_RUNTIME_DIR`.
fn cmd(tmp: &Dir, run: &Dir, args: &[&str]) -> Command {
    cmd_with(&config(), tmp, run, args)
}

/// [`cmd`] with another config. `args` are the options and the mode in any
/// order (`--sim exec M114`): the mode goes first (`serve` if none), then
/// `--config`, then the rest in order.
fn cmd_with(config: &Path, tmp: &Dir, run: &Dir, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ks-printer"));
    let mode = args
        .iter()
        .position(|a| matches!(*a, "check" | "run" | "print" | "exec"));
    c.arg(mode.map_or("serve", |i| args[i]));
    c.arg("--config")
        .arg(config)
        .args(
            args.iter()
                .enumerate()
                .filter(|(i, _)| Some(*i) != mode)
                .map(|(_, a)| a),
        )
        .env("TMPDIR", &tmp.0)
        .env("XDG_RUNTIME_DIR", &run.0)
        .env_remove("KISEKI_LOCK_DIR")
        .env_remove("KISEKI_DATA")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

/// Kills the child if the test fails early.
struct Proc(Option<Child>);

impl Proc {
    fn new(c: &mut Command) -> Proc {
        Proc(Some(c.spawn().unwrap()))
    }
    fn child(&mut self) -> &mut Child {
        self.0.as_mut().unwrap()
    }
    fn id(&self) -> u32 {
        self.0.as_ref().unwrap().id()
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        if let Some(c) = self.0.as_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// Wait for a child to exit (at most `secs`), with its output.
fn finish(p: Proc, secs: u64) -> Output {
    let mut p = p;
    let end = Instant::now() + Duration::from_secs(secs);
    while p.child().try_wait().unwrap().is_none() {
        assert!(
            Instant::now() < end,
            "the one-shot did not end within {secs} s"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    p.0.take().unwrap().wait_with_output().unwrap()
}

fn run(tmp: &Dir, rt: &Dir, args: &[&str]) -> Output {
    finish(Proc::new(&mut cmd(tmp, rt, args)), 120)
}

fn text(o: &Output) -> String {
    format!(
        "status {:?}\nstdout:\n{}\nstderr:\n{}",
        o.status.code(),
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// The command line of K-729: `--config` is global (before or after the
/// subcommand), a subcommand is required, `serve` is the daemon, and the
/// renamed flags say so. Nothing here starts a printer.
#[test]
fn global_config_serve_and_the_renamed_flags() {
    let (tmp, rt) = (Dir::new("tmp"), Dir::new("rt"));
    let cfg = config();
    let go = |args: &[&str]| -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ks-printer"));
        c.args(args)
            .env("TMPDIR", &tmp.0)
            .env("XDG_RUNTIME_DIR", &rt.0)
            .env("XDG_CONFIG_HOME", tmp.0.join("xdg"))
            .env_remove("KISEKI_CONFIG")
            .env_remove("KISEKI_LOCK_DIR")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        finish(Proc::new(&mut c), 60)
    };
    let stderr = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();
    let c = cfg.to_str().unwrap();
    // `--config` before and after the subcommand: the same check.
    for args in [["--config", c, "check"], ["check", "--config", c]] {
        let o = go(&args);
        assert_eq!(o.status.code(), Some(0), "{args:?}: {}", text(&o));
        assert!(String::from_utf8_lossy(&o.stdout).contains("Cartesian kinematics"));
    }
    // A mode that reads a config needs one (64), the error names the three
    // places it looked; `replay` takes none.
    let o = go(&["check"]);
    assert_eq!(o.status.code(), Some(64), "{}", text(&o));
    let e = stderr(&o);
    assert!(
        e.contains("--config FILE")
            && e.contains("$KISEKI_CONFIG")
            && e.contains("xdg/kiseki/printer.kdl"),
        "{}",
        text(&o)
    );
    // `$KISEKI_CONFIG`, then the XDG file, give the config without the flag.
    let mut k = Command::new(env!("CARGO_BIN_EXE_ks-printer"));
    k.args(["check", "--sim"])
        .env("TMPDIR", &tmp.0)
        .env("XDG_RUNTIME_DIR", &rt.0)
        .env("XDG_CONFIG_HOME", tmp.0.join("xdg"))
        .env("KISEKI_CONFIG", c)
        .env_remove("KISEKI_LOCK_DIR")
        .env_remove("KISEKI_DATA")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let o = finish(Proc::new(&mut k), 60);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(stderr(&o).contains(c), "{}", text(&o));
    std::fs::create_dir_all(tmp.0.join("xdg/kiseki")).unwrap();
    // the config sits elsewhere: it includes the fixture through a link, and
    // the boards are found beside it
    let xk = tmp.0.join("xdg/kiseki");
    std::os::unix::fs::symlink(root().join("configs/printers"), xk.join("printers")).unwrap();
    std::os::unix::fs::symlink(root().join("configs/boards"), xk.join("boards")).unwrap();
    std::fs::write(
        xk.join("printer.kdl"),
        "format-version 1\ninclude \"printers/ender3-skr-mini-test-fixture.kdl\"\n",
    )
    .unwrap();
    let mut x = Command::new(env!("CARGO_BIN_EXE_ks-printer"));
    x.args(["check", "--sim"])
        .env("TMPDIR", &tmp.0)
        .env("XDG_RUNTIME_DIR", &rt.0)
        .env("XDG_CONFIG_HOME", tmp.0.join("xdg"))
        .env_remove("KISEKI_CONFIG")
        .env_remove("KISEKI_LOCK_DIR")
        .env_remove("KISEKI_DATA")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let o = finish(Proc::new(&mut x), 60);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(
        stderr(&o).contains("xdg/kiseki/printer.kdl"),
        "{}",
        text(&o)
    );
    let o = go(&["replay", "x.ksmon", "--config", c]);
    assert_eq!(o.status.code(), Some(64), "{}", text(&o));
    // The positional config is gone.
    let o = go(&["check", c]);
    assert_eq!(o.status.code(), Some(64), "{}", text(&o));
    // Bare `ks-printer` prints the help, listing `serve` first.
    let o = go(&[]);
    let help = format!("{}{}", String::from_utf8_lossy(&o.stdout), stderr(&o));
    let (s, ch) = (help.find("  serve"), help.find("  check"));
    assert!(s.is_some() && s < ch, "{help}");
    // A config alone: a usage error that names `serve`.
    let o = go(&["--config", c]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(
        stderr(&o).contains(&format!("ks-printer serve --config {c}")),
        "{}",
        text(&o)
    );
    // The old daemon lines get the `serve` tip (exit 1, no mode).
    let o = go(&["--config", c, "--socket", "/s"]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(
        stderr(&o).contains(&format!("ks-printer serve --config {c} --socket /s")),
        "{}",
        text(&o)
    );
    // Bare `token`: a usage error (64) naming its verbs, never the `serve` tip.
    for a in [&["token"][..], &["token", "--config", c][..]] {
        let o = go(a);
        assert_eq!(o.status.code(), Some(64), "{a:?}: {}", text(&o));
        assert!(!stderr(&o).contains("serve --config"), "{}", text(&o));
    }
    assert!(stderr(&go(&["token", "--config", c])).contains("token add|list|remove"));
    // A repeated `--config` is refused; a hint only where the flag exists.
    let o = go(&["--config", c, "check", "--config", c, "--sim"]);
    assert_eq!(o.status.code(), Some(64), "{}", text(&o));
    assert!(stderr(&o).contains("more than once"), "{}", text(&o));
    let o = go(&["check", "--config", c, "--sim", "--seed", "3"]);
    assert!(!stderr(&o).contains("renamed"), "{}", text(&o));
    let o = go(&["replay", "x.ksmon", "--pace", "2"]);
    assert_eq!(o.status.code(), Some(64), "{}", text(&o));
    assert!(stderr(&o).contains("--speed"), "{}", text(&o));
    // `serve` is the daemon: it starts, answers `--sim` options and stops
    // on SIGTERM; the renamed flags are refused with their new names.
    for (old, new) in [
        ("--seed", "--sim-seed"),
        ("--pace", "--sim-pace"),
        ("--realtime", "--sim-realtime"),
    ] {
        for mode in ["serve", "run", "exec"] {
            let mut a = vec![mode, "--config", c, "--sim", old];
            if old != "--realtime" {
                a.push("2");
            }
            let o = go(&a);
            let want = if mode == "serve" { 1 } else { 64 };
            assert_eq!(o.status.code(), Some(want), "{a:?}: {}", text(&o));
            assert!(
                stderr(&o).contains(&format!("{old} was renamed to {new}")),
                "{a:?}: {}",
                text(&o)
            );
        }
    }
    let sock = tmp.0.join("serve.sock");
    let data = tmp.0.join("data");
    let mut d = Command::new(env!("CARGO_BIN_EXE_ks-printer"));
    d.args([
        "serve",
        "--sim",
        "--sim-seed",
        "3",
        "--no-listen",
        "--socket",
    ])
    .arg(&sock)
    .arg("--data")
    .arg(&data)
    .arg("--config")
    .arg(&cfg)
    .env("TMPDIR", &tmp.0)
    .env("XDG_RUNTIME_DIR", &rt.0)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    let mut p = Proc::new(&mut d);
    let t0 = Instant::now();
    while !sock.exists() {
        assert!(p.child().try_wait().unwrap().is_none(), "serve exited");
        assert!(t0.elapsed() < Duration::from_secs(60), "no socket");
        std::thread::sleep(Duration::from_millis(50));
    }
    let st = Command::new("kill")
        .args(["-TERM", &p.id().to_string()])
        .status()
        .unwrap();
    assert!(st.success());
    let o = finish(p, 30);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
}

#[test]
fn exit_codes_of_check_run_print_exec_and_usage() {
    let (tmp, rt) = (Dir::new("tmp"), Dir::new("rt"));
    let o = run(&tmp, &rt, &["check"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(String::from_utf8_lossy(&o.stdout).contains("Cartesian kinematics"));

    let bad = tmp.0.join("bad.kdl");
    std::fs::write(&bad, "stepers {}\n").unwrap();
    let mut c = cmd_with(&bad, &tmp, &rt, &["check"]);
    let o = finish(Proc::new(&mut c), 60);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    // A config that does not load: a one-shot is not ready (3).
    let mut c = cmd_with(&bad, &tmp, &rt, &["--sim", "exec", "M114"]);
    let o = finish(Proc::new(&mut c), 60);
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    std::fs::remove_file(&bad).unwrap();
    // A value the saved data overrides: a note, and the check passes.
    let over = tmp.0.join("over.kdl");
    let saved = tmp.0.join("over.saved-data.kdl");
    let fixture = root().join("configs/printers/ender3-skr-mini-test-fixture.kdl");
    std::fs::copy(fixture, &over).unwrap();
    std::fs::write(
        &saved,
        "format-version 1\nheater \"hotend\" { control \"pid\" { kp 0.5; ki 0.01; kd 1; }; }\n",
    )
    .unwrap();
    let boards = root().join("configs/boards");
    let boards = boards.to_str().unwrap();
    for effective in [&[][..], &["--effective"]] {
        let mut args = vec!["--board-dir", boards, "check"];
        args.extend(effective);
        let o = finish(Proc::new(&mut cmd_with(&over, &tmp, &rt, &args)), 60);
        assert_eq!(o.status.code(), Some(0), "{}", text(&o));
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(
            err.contains("note: ") && err.contains("(over.saved-data.kdl:2)"),
            "{}",
            text(&o)
        );
    }
    std::fs::remove_file(&over).unwrap();
    std::fs::remove_file(&saved).unwrap();
    // `check --overlay`: the overlays applied, in order; plain `check` lists
    // them; an unknown name is an error.
    let plates = tmp.0.join("plates.kdl");
    std::fs::write(
        &plates,
        "format-version 1\ninclude \"ender3-skr-mini-test-fixture.kdl\"\noverlay \"smooth\" {\n    alias \"Smooth PEI\"\n    eddy-probe \"eddy\" { calibration; }\n}\noverlay \"rough\"\n",
    )
    .unwrap();
    let includes = root().join("configs/printers");
    for (extra, code, out, err) in [
        (&[][..], 0, "overlay \"smooth\", alias \"Smooth PEI\" (", ""),
        (
            &["--overlay", "smooth pei", "--overlay", "rough"],
            0,
            "checked with overlays, in this order: smooth, rough",
            "",
        ),
        (
            &["--effective", "--overlay", "smooth"],
            0,
            "calibration  // plates.kdl:5",
            "",
        ),
        (
            &["--effective"],
            0,
            "overlay \"smooth\" {  // plates.kdl:3",
            "",
        ),
        (&["--overlay", "smoth"], 1, "", "did you mean `smooth`?"),
        (
            &["--effective", "--overlay", "smoth"],
            1,
            "",
            "did you mean `smooth`?",
        ),
    ] {
        let mut args = vec![
            "--board-dir",
            boards,
            "--include-dir",
            includes.to_str().unwrap(),
            "check",
        ];
        args.extend(extra);
        let o = finish(Proc::new(&mut cmd_with(&plates, &tmp, &rt, &args)), 60);
        assert_eq!(o.status.code(), Some(code), "{}", text(&o));
        assert!(
            String::from_utf8_lossy(&o.stdout).contains(out)
                && String::from_utf8_lossy(&o.stderr).contains(err),
            "{extra:?}: {}",
            text(&o)
        );
    }
    std::fs::remove_file(&plates).unwrap();
    // A macro body error is a config error with the body's line.
    let badm = tmp.0.join("badm.kdl");
    std::fs::write(
        &badm,
        "format-version 1\ninclude \"ender3-skr-mini-test-fixture.kdl\"\ngcode-macro \"M\" {\n    gcode \"\"\"\n        G28\n        G1 X{nope}\n        \"\"\"\n}\n",
    )
    .unwrap();
    let dirs = root().join("configs/printers");
    let boards = root().join("configs/boards");
    let mut c = cmd_with(
        &badm,
        &tmp,
        &rt,
        &[
            "--include-dir",
            dirs.to_str().unwrap(),
            "--board-dir",
            boards.to_str().unwrap(),
            "check",
        ],
    );
    let o = finish(Proc::new(&mut c), 60);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(
        text(&o).contains("badm.kdl:6:14") && text(&o).contains("unknown name `nope`"),
        "{}",
        text(&o)
    );
    // `check --effective`: the merged config on stdout (the macro line
    // from badm.kdl, the fixture's lines from the fixture), the check's
    // error on stderr, exit 1.
    let mut c = cmd_with(
        &badm,
        &tmp,
        &rt,
        &[
            "--include-dir",
            dirs.to_str().unwrap(),
            "--board-dir",
            boards.to_str().unwrap(),
            "check",
            "--effective",
        ],
    );
    let o = finish(Proc::new(&mut c), 60);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        out.starts_with("// The effective config of ")
            && out.contains("\nformat-version 1\n")
            && !out.contains("\ninclude ")
            && out.contains("gcode-macro \"M\" {  // badm.kdl:3\n")
            && out.contains("kinematics \"cartesian\" {  // ")
            && !out.contains("Cartesian kinematics"),
        "{}",
        text(&o)
    );
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("unknown name `nope`"),
        "{}",
        text(&o)
    );
    std::fs::remove_file(&badm).unwrap();
    // A config that loads and a real start refuses (a CAN bridge on a chip
    // without bridge firmware): `check --effective` exits as `check` does.
    let bridge = tmp.0.join("bridge.kdl");
    std::fs::write(
        &bridge,
        "format-version 1\ninclude \"ender3-skr-mini-test-fixture.kdl\"\ndevice \"f\" board=\"stm32f103-usb-check\" {\n    link \"usb\" id=\"f\"\n    bridge \"can\" interface=\"can0\"\n    firmware {\n        status-pin \"PC13\"\n    }\n}\n",
    )
    .unwrap();
    let checks = root().join("fw/test-configs/boards");
    for (sim, code) in [(&[][..], 1), (&["--sim"], 0)] {
        for effective in [&[][..], &["--effective"]] {
            let mut args = vec![
                "--include-dir",
                dirs.to_str().unwrap(),
                "--board-dir",
                boards.to_str().unwrap(),
                "--board-dir",
                checks.to_str().unwrap(),
            ];
            args.extend(sim);
            args.push("check");
            args.extend(effective);
            let o = finish(Proc::new(&mut cmd_with(&bridge, &tmp, &rt, &args)), 60);
            assert_eq!(o.status.code(), Some(code), "{}", text(&o));
            assert_eq!(
                text(&o).contains("a real start refuses it"),
                code == 1,
                "{}",
                text(&o)
            );
        }
    }
    std::fs::remove_file(&bridge).unwrap();

    for args in [
        &["run"][..],
        &["--sim", "exec"],
        &["--sim", "--no-listen", "exec", "M114"],
        &["--sim", "--sim-pace", "2", "--sim-realtime", "exec", "M114"],
        &["--bogus", "check"],
    ] {
        let o = run(&tmp, &rt, args);
        assert_eq!(o.status.code(), Some(64), "{args:?}: {}", text(&o));
    }

    let small = root().join("data/test-data/small-print.gcode");
    for word in ["run", "print"] {
        let o = run(&tmp, &rt, &["--sim", word, small.to_str().unwrap()]);
        assert_eq!(o.status.code(), Some(0), "{word}: {}", text(&o));
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(out.contains("job done: 58 lines of 58"), "{word}: {out}");
    }
    let o = run(&tmp, &rt, &["--sim", "run", "/nonexistent/file.gcode"]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));

    let o = run(
        &tmp,
        &rt,
        &["--sim", "exec", "M17", "G28", "G1 X9999", "M114"],
    );
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        !out.contains("X:"),
        "M114 after the failing line ran: {out}"
    );
    assert!(String::from_utf8_lossy(&o.stderr).contains("G1 X9999:"));

    let o = run(
        &tmp,
        &rt,
        &[
            "--sim",
            "--quiet",
            "exec",
            "M17",
            "G28",
            "G1 X33 F6000",
            "M114",
        ],
    );
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    // `--quiet`: no output lines.
    assert!(o.stdout.is_empty(), "{}", text(&o));
    let o = run(
        &tmp,
        &rt,
        &["--sim", "exec", "M17", "G28", "G1 X33 F6000", "M114"],
    );
    assert!(
        String::from_utf8_lossy(&o.stdout).contains("X:33.0000"),
        "{}",
        text(&o)
    );

    // A `;` starts a comment, never a new line (user decision 2026-12-03):
    // the commented-out heater lines set no heater.
    let o = run(
        &tmp,
        &rt,
        &[
            "--sim",
            "exec",
            "M17",
            "G28",
            "G1 X1 ; M104 S200",
            "M105 ; M104 S240",
            "M105",
        ],
    );
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(!out.contains("/200") && !out.contains("/240"), "{out}");
    assert!(out.contains("/0.0"), "{out}");

    // Nothing left behind: no private data directory, no socket.
    assert_eq!(tmp.entries(), Vec::<String>::new());
    assert_eq!(rt.entries(), Vec::<String>::new());
}

/// Socket inodes of a process that are listening (TCP, TCP6 or Unix).
fn listening(pid: u32) -> Vec<String> {
    let mut inodes = BTreeSet::new();
    let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
        return Vec::new();
    };
    for fd in fds.flatten() {
        if let Ok(l) = std::fs::read_link(fd.path())
            && let Some(i) = l
                .to_str()
                .and_then(|s| s.strip_prefix("socket:["))
                .and_then(|s| s.strip_suffix(']'))
        {
            inodes.insert(i.to_string());
        }
    }
    let mut found = Vec::new();
    for t in ["tcp", "tcp6"] {
        let s = std::fs::read_to_string(format!("/proc/{pid}/net/{t}")).unwrap_or_default();
        for l in s.lines().skip(1) {
            let f: Vec<&str> = l.split_whitespace().collect();
            // st 0A: LISTEN; field 9: inode.
            if f.len() > 9 && f[3] == "0A" && inodes.contains(f[9]) {
                found.push(format!("{t} {}", f[1]));
            }
        }
    }
    let s = std::fs::read_to_string(format!("/proc/{pid}/net/unix")).unwrap_or_default();
    for l in s.lines().skip(1) {
        let f: Vec<&str> = l.split_whitespace().collect();
        // Flags 00010000: __SO_ACCEPTCON (listening); field 6: inode.
        if f.len() > 6 && f[3] == "00010000" && inodes.contains(f[6]) {
            found.push(format!("unix {}", f.get(7).unwrap_or(&"")));
        }
    }
    found
}

/// Two one-shots at once share nothing: neither listens, neither leaves a
/// file, both succeed.
#[test]
fn two_oneshots_in_parallel_listen_nowhere_and_leave_nothing() {
    let (tmp, rt) = (Dir::new("tmp"), Dir::new("rt"));
    let args = ["--sim", "--sim-pace", "10", "exec", "M17", "G4 S10", "M105"];
    let a = Proc::new(&mut cmd(&tmp, &rt, &args));
    let b = Proc::new(&mut cmd(&tmp, &rt, &args));
    // Look while both run (the dwell is 1 s of real time at 10x).
    let end = Instant::now() + Duration::from_secs(30);
    let mut looked = 0;
    while Instant::now() < end && looked < 20 {
        for p in [&a, &b] {
            let l = listening(p.id());
            assert!(l.is_empty(), "a one-shot listens: {l:?}");
        }
        looked += 1;
        std::thread::sleep(Duration::from_millis(50));
    }
    let (oa, ob) = (finish(a, 120), finish(b, 120));
    assert_eq!(oa.status.code(), Some(0), "{}", text(&oa));
    assert_eq!(ob.status.code(), Some(0), "{}", text(&ob));
    assert_eq!(tmp.entries(), Vec::<String>::new());
    assert_eq!(rt.entries(), Vec::<String>::new());
}

/// `--telemetry --listen ADDR` gives a one-shot the monitor feed on its
/// port; without
/// `--listen` the flag is refused, and no raw socket is left behind.
#[test]
fn a_oneshot_serves_the_monitor_feed_with_telemetry_and_listen() {
    use kiseki_httpd::tungstenite::{self, Message};
    let (tmp, rt) = (Dir::new("tmp"), Dir::new("rt"));
    let e = finish(
        Proc::new(&mut cmd(
            &tmp,
            &rt,
            &["--sim", "--telemetry", "exec", "M105"],
        )),
        60,
    );
    assert_eq!(e.status.code(), Some(64), "{}", text(&e));
    assert!(text(&e).contains("--listen"), "{}", text(&e));
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr = format!("127.0.0.1:{port}");
    // A dwell of 1 s of real time at 10x.
    let args = [
        "--sim",
        "--sim-pace",
        "10",
        "--telemetry",
        "--listen",
        &addr,
        "exec",
        "M17",
        "G4 S10",
    ];
    let p = Proc::new(&mut cmd(&tmp, &rt, &args));
    let end = Instant::now() + Duration::from_secs(30);
    let (mut hello, mut snaps) = (false, 0);
    'connect: while Instant::now() < end {
        let Ok(s) = std::net::TcpStream::connect(&addr) else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let Ok((mut ws, _)) = tungstenite::client(format!("ws://{addr}/monitor/ws?cap=0"), s)
        else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        for _ in 0..200 {
            let Ok(Message::Text(t)) = ws.read() else {
                break;
            };
            hello |= t.contains("\"hello\"");
            snaps += usize::from(t.contains("\"snap\""));
            if hello && snaps >= 3 {
                break 'connect;
            }
        }
    }
    assert!(hello && snaps >= 3, "hello {hello}, {snaps} snapshots");
    let o = finish(p, 120);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert_eq!(tmp.entries(), Vec::<String>::new());
    assert_eq!(rt.entries(), Vec::<String>::new());
}

fn kill(pid: u32, sig: &str) {
    let st = Command::new("kill")
        .args([sig, &pid.to_string()])
        .status()
        .unwrap();
    assert!(st.success(), "kill {sig} {pid}");
}

/// Start `run` paced, wait for the job to be running, send `sigs` (one
/// stop, or two at once); the output.
///
/// Two stops go to a process frozen by SIGSTOP and SIGCONT delivers them
/// together: both are pending at once, so the second is counted right
/// after the first. Sent one after the other, a loaded machine could let
/// the cancel end the job between them, and signal-hook's iterator merges
/// a repeat of the same signal it has not yet read (two SIGINTs counted
/// as one), both giving 130 (ksk-b3cn). Two pending SIGINTs merge in the
/// kernel too, so the second stop is a SIGTERM, which the one-shot counts
/// as SIGINT.
///
/// This makes 131 very likely, not certain: the signal thread still
/// handles the two stops one after the other, and the run loop polls the
/// count every 100 ms of daemon time. A 130 from the two-stop case means
/// the signal thread was held off after the first stop for the whole
/// cancel, the end of the job and the shutdown (seconds), not that the
/// second stop was lost. The test only sees the count (exit code and the
/// `signal: emergency stop` line, printed before the halt is sent): the
/// halt itself has no output in the one-shot, so a broken halt path would
/// not fail it (ksk-zmla).
fn interrupted(sigs: &[&str]) -> (Output, Dir) {
    let (tmp, rt) = (Dir::new("tmp"), Dir::new("rt"));
    let small = root().join("data/test-data/small-print.gcode");
    let mut p = Proc::new(&mut cmd(
        &tmp,
        &rt,
        &["--sim", "--sim-pace", "10", "run", small.to_str().unwrap()],
    ));
    let stdout = p.child().stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for l in BufReader::new(stdout).lines() {
            let Ok(l) = l else { break };
            let _ = tx.send(l);
        }
    });
    let end = Instant::now() + Duration::from_secs(60);
    let mut lines = Vec::new();
    loop {
        let l = rx
            .recv_timeout(end.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|_| panic!("the job never ran: {lines:?}"));
        let running = l.starts_with("running");
        lines.push(l);
        if running {
            break;
        }
    }
    let frozen = sigs.len() > 1;
    if frozen {
        kill(p.id(), "-STOP");
    }
    for s in sigs {
        kill(p.id(), s);
    }
    if frozen {
        kill(p.id(), "-CONT");
    }
    let o = finish(p, 60);
    let mut rest: Vec<String> = rx.try_iter().collect();
    lines.append(&mut rest);
    let mut o = o;
    o.stdout = lines.join("\n").into_bytes();
    assert_eq!(tmp.entries(), Vec::<String>::new());
    (o, rt)
}

#[test]
fn a_first_sigint_cancels_with_130_a_second_halts_with_131() {
    let (o, _rt) = interrupted(&["-INT"]);
    assert_eq!(o.status.code(), Some(130), "{}", text(&o));
    assert!(
        String::from_utf8_lossy(&o.stdout).contains("job cancelled"),
        "{}",
        text(&o)
    );
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(!err.contains("signal: emergency stop"), "{}", text(&o));
    // The second stop arrives while the first is still unhandled, so
    // before the cancel can have ended the job.
    let (o, _rt) = interrupted(&["-INT", "-TERM"]);
    assert_eq!(o.status.code(), Some(131), "{}", text(&o));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("signal: stopping cleanly"), "{}", text(&o));
    assert!(err.contains("signal: emergency stop"), "{}", text(&o));
}

/// `exec --file FILE --stats` (binaries slice 2): one batch, the
/// statistics report, the first-error stop, `-` for stdin; the slice's
/// options and their usage errors.
#[test]
fn exec_file_with_stats_and_the_sim_options() {
    let (tmp, rt) = (Dir::new("tmp"), Dir::new("rt"));
    let files = Dir::new("files");
    let f = files.0.join("square.gcode");
    std::fs::write(
        &f,
        "M17\nG28\nG1 X20 Y20 F6000\nG1 X60 Y20\nG1 X60 Y60\nG1 X20 Y60\nG1 X20 Y20\nM114\n",
    )
    .unwrap();
    let fs = f.to_str().unwrap();
    let o = run(&tmp, &rt, &["--sim", "exec", "--file", fs, "--stats"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("X:20.0000 Y:20.0000"), "{out}");
    assert!(out.contains("8 lines ok; machine ready"), "{out}");
    assert!(out.contains("motion: 5 moves (5 queued)"), "{out}");
    assert!(out.contains("  device main: least queued motion"), "{out}");
    assert!(out.contains("classic CAN frames"), "{out}");
    // Without --stats: the output only.
    let o = run(&tmp, &rt, &["--sim", "exec", "--file", fs]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(!String::from_utf8_lossy(&o.stdout).contains("motion:"));

    let bad = files.0.join("bad.gcode");
    std::fs::write(&bad, "M17\nG28\nG1 X9999\nM114\n").unwrap();
    let o = run(
        &tmp,
        &rt,
        &["--sim", "exec", "--file", bad.to_str().unwrap()],
    );
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(
        !String::from_utf8_lossy(&o.stdout).contains("X:"),
        "{}",
        text(&o)
    );
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("line 3 `G1 X9999`:"),
        "{}",
        text(&o)
    );
    let o = run(
        &tmp,
        &rt,
        &["--sim", "exec", "--file", "/nonexistent.gcode"],
    );
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));

    // stdin.
    let mut c = cmd(&tmp, &rt, &["--sim", "exec", "--file", "-"]);
    c.stdin(Stdio::piped());
    let mut p = Proc::new(&mut c);
    {
        use std::io::Write;
        let mut i = p.child().stdin.take().unwrap();
        i.write_all(b"M17\nG28\nG1 X44 F6000\nM114\n").unwrap();
    }
    let o = finish(p, 120);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(
        String::from_utf8_lossy(&o.stdout).contains("X:44.0000"),
        "{}",
        text(&o)
    );

    // The options of slice 2.
    let o = run(
        &tmp,
        &rt,
        &[
            "--sim",
            "--sim-start",
            "10,20,5",
            "--unknown",
            "error",
            "--stop-at-corners",
            "--merge-tolerance",
            "0.5",
            "--allow-firmware-mismatch",
            "exec",
            "M114",
        ],
    );
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    for args in [
        &["--sim-start", "1,2,3", "exec", "M114"][..],
        &["--sim-bed-tilt", "0,0,0", "check"],
        &["--sim", "--sim-pty", "exec", "M114"],
        &["--sim", "--sim-scale", "2", "exec", "M114"],
        &["--sim", "--force-can-reset", "exec", "M114"],
        &["--sim", "--sim-start", "1,2", "exec", "M114"],
        &["--sim", "--merge-tolerance", "3", "exec", "M114"],
        &["--sim", "--unknown", "bogus", "exec", "M114"],
        &["--sim", "exec", "--stats"],
        &["--sim", "exec", "--file"],
        &["--sim", "exec", "--file", fs, "M114"],
    ] {
        let o = run(&tmp, &rt, args);
        assert_eq!(o.status.code(), Some(64), "{args:?}: {}", text(&o));
    }
    assert_eq!(tmp.entries(), Vec::<String>::new());
    assert_eq!(rt.entries(), Vec::<String>::new());
}

/// `--sim-rotor-error` reaches the simulated printer: a motor it does not
/// have is refused there.
#[test]
fn a_rotor_error_of_an_unknown_motor_is_refused() {
    let (tmp, rt) = (Dir::new("rotor-tmp"), Dir::new("rotor-rt"));
    let cfg = root().join("configs/printers/sovol-zero.kdl");
    let o = finish(
        Proc::new(
            Command::new(env!("CARGO_BIN_EXE_ks-printer"))
                .env("TMPDIR", &tmp.0)
                .env("XDG_RUNTIME_DIR", &rt.0)
                .args(["exec", "--config", cfg.to_str().unwrap(), "--sim"])
                .args(["--sim-rotor-error", "nope:1:20/20/0", "M114"])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        ),
        120,
    );
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    assert!(text(&o).contains("no stepper `nope`"), "{}", text(&o));
}

/// Both rotor options in a daemon: it runs with them, and a client reads the
/// counter where `--sim-mscnt` put it.
#[test]
fn a_running_daemon_takes_the_rotor_options() {
    use std::io::Write as _;
    let (tmp, rt) = (Dir::new("rotor-d-tmp"), Dir::new("rotor-d-rt"));
    let cfg = root().join("configs/printers/sovol-zero.kdl");
    let sock = tmp.0.join("serve.sock");
    let mut p = Proc::new(
        Command::new(env!("CARGO_BIN_EXE_ks-printer"))
            .env("TMPDIR", &tmp.0)
            .env("XDG_RUNTIME_DIR", &rt.0)
            .args(["serve", "--sim", "--no-listen"])
            .args(["--sim-rotor-error", "belt-x:1:20/20/0"])
            .args(["--sim-mscnt", "belt-x:400"])
            .arg("--config")
            .arg(&cfg)
            .arg("--data")
            .arg(tmp.0.join("data"))
            .arg("--socket")
            .arg(&sock)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let ask = |method: &str, params: &str| -> String {
        let mut c = std::os::unix::net::UnixStream::connect(&sock).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        writeln!(c, r#"{{"id":7,"method":"{method}","params":{params}}}"#).unwrap();
        let lines = BufReader::new(c).lines();
        let mut answers = lines.map_while(Result::ok).take(50);
        answers.find(|l| l.contains(r#""id":7"#)).unwrap()
    };
    let t0 = Instant::now();
    let read = r#"{"motor":"belt-x","reg":106}"#;
    // Refused until the drivers are set up.
    let answer = loop {
        assert!(p.child().try_wait().unwrap().is_none(), "serve exited");
        assert!(t0.elapsed() < Duration::from_secs(90), "not up");
        std::thread::sleep(Duration::from_millis(100));
        if sock.exists() {
            let a = ask("driver.reg.read", read);
            if a.contains(r#""value""#) {
                break a;
            }
        }
    };
    assert!(answer.contains(r#""value":400"#), "{answer}");
}

/// Review finding 1: a one-shot whose stdout and stderr are closed (a
/// reader that went away, `| head`) never panics on the failed write; it
/// ends through the normal shutdown path (exit 0: the daemon's shutdown,
/// every heater off and motor released, ran) and leaves no private
/// directory behind.
#[test]
fn a_closed_stdout_and_stderr_end_by_the_shutdown_path() {
    let (tmp, rt) = (Dir::new("epipe-tmp"), Dir::new("epipe-rt"));
    let mut p = Proc::new(&mut cmd(
        &tmp,
        &rt,
        &[
            "--sim",
            "exec",
            "M104 S200",
            "M105",
            "M17",
            "G4 S1",
            "M105",
            "M105",
        ],
    ));
    // Close the read ends at once: every write of the child fails (EPIPE).
    drop(p.child().stdout.take());
    drop(p.child().stderr.take());
    let o = finish(p, 120);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(tmp.entries().is_empty(), "left behind: {:?}", tmp.entries());
}

/// On real devices (no `--sim`) a one-shot without `--data` refuses when
/// the daemon's persisted latch is set, before any device is opened (user
/// decision 2026-12-03); it reads the file and never changes it. Without
/// the file it goes on to the devices (none here: not ready, exit 3 too,
/// but for that reason).
#[test]
fn a_real_one_shot_refuses_on_the_persisted_latch() {
    let (tmp, rt, xdg, home) = (
        Dir::new("latch-t"),
        Dir::new("latch-r"),
        Dir::new("latch-x"),
        Dir::new("latch-h"),
    );
    // Every run with a scratch HOME: the one-shot also reads the latch at
    // `$HOME/.local/share/kiseki` (review finding 1).
    let cmd = |tmp: &Dir, rt: &Dir, args: &[&str]| {
        let mut c = cmd(tmp, rt, args);
        c.env("HOME", &home.0).env_remove("XDG_DATA_HOME");
        c
    };
    let dir = xdg.0.join("kiseki/state/ender3-skr-mini-test-fixture");
    std::fs::create_dir_all(&dir).unwrap();
    let latch = dir.join("estop-latched");
    std::fs::write(&latch, "estop from the API\n").unwrap();
    let o = cmd(&tmp, &rt, &["exec", "M105"])
        .env("XDG_DATA_HOME", &xdg.0)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("emergency-stop latch"), "{err}");
    assert!(err.contains("ks recover"), "{err}");
    assert_eq!(
        std::fs::read_to_string(&latch).unwrap(),
        "estop from the API\n"
    );
    assert_eq!(tmp.entries(), Vec::<String>::new());

    // The simulator does not look at it.
    let o = cmd(&tmp, &rt, &["--sim", "exec", "M105"])
        .env("XDG_DATA_HOME", &xdg.0)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));

    // No latch: past the check, to the (absent) device.
    std::fs::remove_file(&latch).unwrap();
    let o = cmd(&tmp, &rt, &["exec", "M105"])
        .env("XDG_DATA_HOME", &xdg.0)
        .output()
        .unwrap();
    assert!(
        !String::from_utf8_lossy(&o.stderr).contains("emergency-stop latch"),
        "{}",
        text(&o)
    );
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);

    // `KISEKI_DATA` names the data directory, over `XDG_DATA_HOME` (K-853).
    let kd = Dir::new("latch-k");
    let kdir = kd.0.join("state/ender3-skr-mini-test-fixture");
    std::fs::create_dir_all(&kdir).unwrap();
    std::fs::write(kdir.join("estop-latched"), "estop\n").unwrap();
    let o = cmd(&tmp, &rt, &["exec", "M105"])
        .env("XDG_DATA_HOME", &xdg.0)
        .env("KISEKI_DATA", &kd.0)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("emergency-stop latch"), "{err}");
    assert!(err.contains(kdir.to_str().unwrap()), "{err}");
    std::fs::remove_file(kdir.join("estop-latched")).unwrap();

    // Review finding 1: the daemon under the systemd user manager sees
    // neither `KISEKI_DATA` nor `XDG_DATA_HOME` and keeps its latch at
    // `$HOME/.local/share/kiseki`; a shell with either set still refuses.
    let hdir = home
        .0
        .join(".local/share/kiseki/state/ender3-skr-mini-test-fixture");
    std::fs::create_dir_all(&hdir).unwrap();
    std::fs::write(hdir.join("estop-latched"), "estop\n").unwrap();
    for (var, val) in [("KISEKI_DATA", &kd.0), ("XDG_DATA_HOME", &xdg.0)] {
        let o = cmd(&tmp, &rt, &["exec", "M105"])
            .env(var, val)
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(3), "{var}: {}", text(&o));
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(err.contains("emergency-stop latch"), "{var}: {err}");
        assert!(err.contains(hdir.to_str().unwrap()), "{var}: {err}");
    }
    // And the one at `$XDG_DATA_HOME/kiseki` with `KISEKI_DATA` elsewhere.
    std::fs::remove_file(hdir.join("estop-latched")).unwrap();
    std::fs::write(&latch, "estop\n").unwrap();
    let o = cmd(&tmp, &rt, &["exec", "M105"])
        .env("XDG_DATA_HOME", &xdg.0)
        .env("KISEKI_DATA", &kd.0)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains(latch.to_str().unwrap()),
        "{}",
        text(&o)
    );
}

/// A one-shot on real devices without `--data` also refuses on a latch
/// of an earlier layout in every candidate data directory (K-861):
/// `<root>/<printer>/estop-latched` (K-853, and the defaults before it)
/// and `<root>/estop-latched` (`--data` naming the printer's own directory
/// before K-853). It never changes the file.
#[test]
fn a_real_one_shot_refuses_on_a_latch_of_an_old_layout() {
    let (tmp, rt, kd, xdg, home) = (
        Dir::new("oldl1-t"),
        Dir::new("oldl1-r"),
        Dir::new("oldl1-k"),
        Dir::new("oldl1-x"),
        Dir::new("oldl1-h"),
    );
    let roots = [
        kd.0.clone(),
        xdg.0.join("kiseki"),
        home.0.join(".local/share/kiseki"),
    ];
    for root in &roots {
        for old in [
            root.join("ender3-skr-mini-test-fixture/estop-latched"),
            root.join("estop-latched"),
        ] {
            std::fs::create_dir_all(old.parent().unwrap()).unwrap();
            std::fs::write(&old, "old stop\n").unwrap();
            let o = cmd(&tmp, &rt, &["exec", "M105"])
                .env("KISEKI_DATA", &kd.0)
                .env("XDG_DATA_HOME", &xdg.0)
                .env("HOME", &home.0)
                .output()
                .unwrap();
            let t = text(&o);
            assert_eq!(o.status.code(), Some(3), "{}: {t}", old.display());
            assert!(t.contains("emergency-stop latch"), "{t}");
            assert!(t.contains(old.to_str().unwrap()), "{t}");
            assert_eq!(std::fs::read_to_string(&old).unwrap(), "old stop\n");
            std::fs::remove_file(&old).unwrap();
        }
    }
    // None left: past the check.
    let o = cmd(&tmp, &rt, &["exec", "M105"])
        .env("KISEKI_DATA", &kd.0)
        .env("XDG_DATA_HOME", &xdg.0)
        .env("HOME", &home.0)
        .output()
        .unwrap();
    assert!(!text(&o).contains("emergency-stop latch"), "{}", text(&o));
    assert_eq!(tmp.entries(), Vec::<String>::new());
}

/// A latch of an earlier layout counts as set for a run with `--data DIR`
/// (the daemon's case): `DIR/<printer>/estop-latched[-sim]` (K-853 and the
/// defaults before it) and `DIR/estop-latched[-sim]` (before K-853
/// `--data DIR` named the printer's own directory). The run comes up
/// latched (the latch is carried to `DIR/state/<printer>/`), says where
/// the old file is, and never removes it.
#[test]
fn a_latch_of_the_old_data_layout_counts_as_set() {
    let (tmp, rt, data) = (
        Dir::new("oldlatch-t"),
        Dir::new("oldlatch-r"),
        Dir::new("oldlatch-d"),
    );
    let d = data.0.to_str().unwrap();
    let new = data
        .0
        .join("state/ender3-skr-mini-test-fixture/estop-latched-sim");
    for old in [
        data.0
            .join("ender3-skr-mini-test-fixture/estop-latched-sim"),
        data.0.join("estop-latched-sim"),
    ] {
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "estop from the API\n").unwrap();
        let o = cmd(&tmp, &rt, &["--sim", "--data", d, "exec", "M105"])
            .output()
            .unwrap();
        let t = text(&o);
        assert_eq!(o.status.code(), Some(3), "{}: {t}", old.display());
        assert!(t.contains("faulted at start"), "{t}");
        assert!(t.contains("old layout"), "{t}");
        assert!(t.contains(old.to_str().unwrap()), "{t}");
        assert_eq!(
            std::fs::read_to_string(&old).unwrap(),
            "estop from the API\n"
        );
        let carried = std::fs::read_to_string(&new).unwrap();
        assert!(carried.contains("estop from the API"), "{carried}");
        assert!(carried.contains(old.to_str().unwrap()), "{carried}");
        std::fs::remove_file(&old).unwrap();
        std::fs::remove_file(&new).unwrap();
    }
    // No old file: nothing carried, the run is not latched.
    let o = cmd(&tmp, &rt, &["--sim", "--data", d, "exec", "M105"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(!new.exists());
}

/// An old-layout latch that cannot be carried (here `DIR/state` is a
/// file) refuses the start: it never runs unlatched, and the old file
/// stays.
#[test]
fn an_old_latch_that_cannot_be_carried_refuses_the_start() {
    let (tmp, rt, data) = (
        Dir::new("oldlatch2-t"),
        Dir::new("oldlatch2-r"),
        Dir::new("oldlatch2-d"),
    );
    let old = data
        .0
        .join("ender3-skr-mini-test-fixture/estop-latched-sim");
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    std::fs::write(&old, "estop\n").unwrap();
    std::fs::write(data.0.join("state"), "not a directory").unwrap();
    let d = data.0.to_str().unwrap();
    let o = cmd(&tmp, &rt, &["--sim", "--data", d, "exec", "M105"])
        .output()
        .unwrap();
    let t = text(&o);
    assert_eq!(o.status.code(), Some(1), "{t}");
    assert!(t.contains("could not be carried"), "{t}");
    assert_eq!(std::fs::read_to_string(&old).unwrap(), "estop\n");
}

/// Delta review finding 2: a panic in a one-shot thread that is neither the
/// main thread nor a daemon thread (here a test helper, feature
/// `test-hooks`, standing for the `keys` or signal thread), during the run
/// and during the shutdown, halts the machine (the latch file is written)
/// and exits 70 through the process-wide watcher, before the run would
/// have ended.
#[test]
fn a_panic_in_any_oneshot_thread_halts_and_exits_70() {
    // The run case paced (the dwell outlasts the 3 s exit timer, so only
    // a halt started at the failure, not the run's own end, passes); the
    // shutdown case as fast as possible.
    for (var, thread, pace) in [
        ("KISEKI_TEST_PANIC_THREAD", "test-helper", "1"),
        ("KISEKI_TEST_PANIC_IN_SHUTDOWN", "test-shutdown", "1000"),
    ] {
        let (tmp, rt, data) = (
            Dir::new("panic-tmp"),
            Dir::new("panic-rt"),
            Dir::new("panic-data"),
        );
        let d = data.0.to_str().unwrap();
        let mut c = cmd(
            &tmp,
            &rt,
            &[
                "--sim",
                "--sim-pace",
                pace,
                "--data",
                d,
                "exec",
                "M17",
                "M104 S200",
                "G4 S10",
                "M105",
            ],
        );
        c.env(var, "1");
        let t0 = Instant::now();
        let o = finish(Proc::new(&mut c), 120);
        let t = text(&o);
        assert_eq!(o.status.code(), Some(70), "{var}: {t}");
        if thread == "test-helper" {
            assert!(t0.elapsed() < Duration::from_secs(8), "{var}: {t}");
        }
        assert!(
            t.contains(&format!("thread `{thread}` failed; halting")),
            "{var}: {t}"
        );
        assert!(
            data.0
                .join("state/ender3-skr-mini-test-fixture/estop-latched-sim")
                .exists(),
            "{var}: no latch: {:?}\n{t}",
            data.entries()
        );
    }
}

/// `check` refuses what every real start refuses before opening anything
/// (a `bridge` node on a chip no bridge firmware is built for: an EBB36's
/// STM32G0 on a USB link); `--sim` takes it. A bridge on the Manta's
/// STM32H723 passes, and so does one on the Sovol Zero's STM32H750
/// (ksk-px0s).
#[test]
fn check_reports_what_a_real_start_refuses() {
    let (tmp, rt) = (Dir::new("tmp"), Dir::new("rt"));
    let kdl = std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl"))
        .unwrap()
        .replacen(
            "    link \"usb\" id=\"trident-manta\"\n",
            "    link \"usb\" id=\"trident-manta\"\n    bridge \"can\" interface=\"can0\"\n",
            1,
        );
    assert!(kdl.contains("bridge \"can\""));
    // A third device on the H750 with a bridge of its own: built.
    let h750 = format!(
        "{kdl}device \"zero\" board=\"sovol-zero-main\" {{\n    link \"usb\" id=\"z\"\n    \
         bridge \"can\" interface=\"can1\"\n}}\n"
    );
    // A third device on a G0 (an EBB36 on USB) with a bridge: no firmware.
    let g0 = format!(
        "{kdl}device \"extra\" board=\"btt-ebb36-v1.2\" {{\n    link \"usb\" id=\"x\"\n    \
         bridge \"can\" interface=\"can1\"\n}}\n"
    );
    let cfgp = tmp.0.join("bridged.kdl");
    std::fs::write(&cfgp, kdl).unwrap();
    let boards = root().join("configs/boards");
    let dirs = root().join("configs/printers");
    let with = |cfgp: &std::path::Path, extra: &[&str]| {
        let mut args = vec![
            "--board-dir",
            boards.to_str().unwrap(),
            "--include-dir",
            dirs.to_str().unwrap(),
        ];
        args.extend_from_slice(extra);
        let mut c = cmd_with(cfgp, &tmp, &rt, &args);
        finish(Proc::new(&mut c), 60)
    };
    let o = with(&cfgp, &["check"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let o = with(&cfgp, &["--sim", "check"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let zero = tmp.0.join("bridged-h750.kdl");
    std::fs::write(&zero, h750).unwrap();
    let o = with(&zero, &["check"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let extra = tmp.0.join("bridged-g0.kdl");
    std::fs::write(&extra, g0).unwrap();
    let o = with(&extra, &["check"]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("device `extra`")
            && err.contains("STM32H723, STM32H743 and STM32H750 only")
            && err.contains("STM32G0")
            && err.contains("a real start refuses it"),
        "{}",
        text(&o)
    );
    let o = with(&extra, &["--sim", "check"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
}

/// The CLI messages' colour choice end to end: `check` on a terminal colours
/// the config warning yellow, `NO_COLOR` gives plain text (K-733).
#[test]
fn terminal_styles_and_no_color_end_to_end() {
    if Command::new("script").arg("--version").output().is_err() {
        eprintln!("script(1) not found: skipping the terminal style check");
        return;
    }
    let run = |no_color: bool| {
        let mut c = Command::new("script");
        c.current_dir(root())
            .env("TERM", "xterm")
            .env_remove("CLICOLOR")
            .env_remove("CLICOLOR_FORCE")
            .args([
                "-qec",
                &format!(
                    "'{}' check --config '{}'",
                    env!("CARGO_BIN_EXE_ks-printer"),
                    config().display()
                ),
                "/dev/null",
            ]);
        if no_color {
            c.env("NO_COLOR", "1");
        } else {
            c.env_remove("NO_COLOR");
        }
        let out = c.output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let coloured = run(false);
    assert!(
        coloured.contains("\x1b[33m") && coloured.contains("warning"),
        "{coloured:?}"
    );
    assert!(!run(true).contains('\x1b'));
}

/// The binary run from a release package (`<pkg>/bin/ks-printer` beside
/// `<pkg>/fw/Cargo.toml` and `<pkg>/configs/`): a config in the XDG place
/// includes a shipped printer config by `printers/...` and gets its boards
/// from the package with no flag, and `check` says where the board came
/// from. The installer's empty stub is one clear error.
#[test]
fn a_release_package_binary_finds_the_shipped_configs() {
    let (tmp, rt) = (Dir::new("pkg-tmp"), Dir::new("pkg-rt"));
    let pkg = tmp.0.join("kiseki");
    std::fs::create_dir_all(pkg.join("bin")).unwrap();
    std::fs::create_dir_all(pkg.join("fw")).unwrap();
    std::fs::write(pkg.join("fw/Cargo.toml"), "").unwrap();
    std::os::unix::fs::symlink(root().join("configs"), pkg.join("configs")).unwrap();
    // A hard link keeps the path the program sees as its own (a symlink
    // would resolve to target/); a copy where linking cannot.
    let exe = pkg.join("bin/ks-printer");
    if std::fs::hard_link(env!("CARGO_BIN_EXE_ks-printer"), &exe).is_err() {
        std::fs::copy(env!("CARGO_BIN_EXE_ks-printer"), &exe).unwrap();
    }
    let xk = tmp.0.join("xdg/kiseki");
    std::fs::create_dir_all(&xk).unwrap();
    let check = |text: &str| -> Output {
        std::fs::write(xk.join("printer.kdl"), text).unwrap();
        let mut x = Command::new(&exe);
        x.args(["check", "--sim"])
            .env("TMPDIR", &tmp.0)
            .env("XDG_RUNTIME_DIR", &rt.0)
            .env("XDG_CONFIG_HOME", tmp.0.join("xdg"))
            .env_remove("KISEKI_CONFIG")
            .env_remove("KISEKI_LOCK_DIR")
            .env_remove("KISEKI_DATA")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        finish(Proc::new(&mut x), 60)
    };
    let o = check("format-version 1\ninclude \"printers/ender3-skr-mini-test-fixture.kdl\"\n");
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let board = pkg.join("configs/boards/btt-skr-mini-e3-v3.0.board.kdl");
    assert!(
        String::from_utf8_lossy(&o.stdout).contains(&format!(
            "board file: {} (the release package's)",
            board.display()
        )),
        "{}",
        text(&o)
    );
    let o = check("format-version 1\n\n// include \"printers/<name>.kdl\"\n");
    assert_ne!(o.status.code(), Some(0), "{}", text(&o));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("no printer is configured yet"),
        "{}",
        text(&o)
    );
}
