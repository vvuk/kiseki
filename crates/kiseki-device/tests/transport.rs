// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Which device `ks-device` talks to: a transport must be named, and the
//! in-process simulated device needs `--sim`.

#![allow(clippy::unwrap_used)]

use std::process::{Command, Output};

/// No default printer config of the machine's own (K-775): `$KISEKI_CONFIG`
/// is out and the XDG directory is one without a `kiseki/printer.kdl`.
fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ks-device"))
        .args(args)
        .env_remove("KISEKI_CONFIG")
        .env("XDG_CONFIG_HOME", "/xdg-none")
        .output()
        .unwrap()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn no_transport_is_refused_naming_the_options() {
    for args in [&[][..], &["identify"][..], &["clock"][..]] {
        let o = run(args);
        assert!(!o.status.success(), "{args:?}");
        let e = stderr(&o);
        for opt in ["--serial", "--can", "--sim"] {
            assert!(e.contains(opt), "{args:?}: {e}");
        }
    }
}

#[test]
fn sim_with_serial_or_can_is_refused() {
    for args in [
        ["--sim", "--serial", "/dev/null"],
        ["--sim", "--can", "can0"],
    ] {
        let o = run(&args);
        assert!(!o.status.success(), "{args:?}");
        assert!(stderr(&o).contains("--sim"), "{args:?}");
    }
}

#[test]
fn sim_runs_the_commands_on_a_simulated_device() {
    let o = run(&["--sim", "identify"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(!o.stdout.is_empty());
}

#[test]
fn sim_runs_tick_bench_on_a_simulated_bench_device() {
    let o = run(&["--sim", "tick-bench", "--profile", "a", "--seconds", "1"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(!o.stdout.is_empty());
}

#[test]
fn sim_bench_flag_is_refused_anywhere_naming_the_replacement() {
    for args in [
        &["--sim", "--sim-bench", "tick-bench"][..],
        &["--sim", "identify", "--sim-bench"],
    ] {
        let o = run(args);
        assert!(!o.status.success(), "{args:?}");
        let e = stderr(&o);
        assert!(
            e.contains("--sim-bench was removed") && e.contains("--sim"),
            "{e}"
        );
    }
}

#[test]
fn sim_with_can_options_is_refused() {
    for args in [
        &["--sim", "--bitrate", "500000", "identify"][..],
        &["--sim", "--force-can-reset", "identify"],
        &["--sim", "--can-fixed-ids", "identify"],
        &["--sim", "--id", "x", "identify"],
    ] {
        let o = run(args);
        assert!(!o.status.success(), "{args:?}");
        assert!(
            stderr(&o).contains("CAN") || stderr(&o).contains("--can"),
            "{args:?}"
        );
    }
}

#[test]
fn commands_with_their_own_options_say_so_after_a_transport() {
    let o = run(&["--sim", "devices"]);
    assert!(!o.status.success());
    let e = stderr(&o);
    assert!(
        e.contains("`devices` takes its own options") && !e.contains("unknown command"),
        "{e}"
    );
}

#[test]
fn tick_bench_option_errors_come_before_the_transport_is_opened() {
    let o = run(&[
        "--serial",
        "/nonexistent/tty",
        "tick-bench",
        "--profile",
        "b",
    ]);
    assert!(!o.status.success());
    let e = stderr(&o);
    assert!(e.contains("--gcode"), "{e}");
    assert!(!e.contains("nonexistent"), "{e}");
    // with a g-code file, the missing config names the three places
    let o = run(&[
        "--serial",
        "/nonexistent/tty",
        "tick-bench",
        "--profile",
        "b",
        "--gcode",
        "x.gcode",
    ]);
    let e = stderr(&o);
    assert!(
        e.contains("--config")
            && e.contains("$KISEKI_CONFIG")
            && e.contains("/xdg-none/kiseki/printer.kdl"),
        "{e}"
    );
    assert!(!e.contains("nonexistent"), "{e}");
}

#[test]
fn bench_stream_and_stream_are_gone() {
    for args in [&["--sim", "bench", "stream"][..], &["--sim", "stream"][..]] {
        let o = run(args);
        assert!(!o.status.success(), "{args:?}");
    }
}

#[test]
fn tick_bench_profile_b_without_config_is_refused_before_anything_runs() {
    let o = run(&["--sim", "tick-bench", "--profile", "b", "--seconds", "1"]);
    assert!(!o.status.success());
    let e = stderr(&o);
    assert!(e.contains("--gcode"), "{e}");
}

/// A usage error exits 2 (documented), also the refusals that need the whole
/// line; a failed command exits 1.
#[test]
fn usage_errors_exit_2() {
    for args in [
        &["--sim", "--serial", "/dev/x", "identify"][..],
        &["--sim", "devices"],
        &["--id", "x", "identify", "--sim"],
        &["--sim-bench"],
        &["clock"],
        &["--sim", "bogus"],
    ] {
        let o = run(args);
        assert_eq!(o.status.code(), Some(2), "{args:?}: {}", stderr(&o));
        assert!(stderr(&o).contains("error:"), "{args:?}");
    }
    let o = run(&["--serial", "/nonexistent/ttyACM9", "identify"]);
    assert_eq!(o.status.code(), Some(1), "{}", stderr(&o));
}
