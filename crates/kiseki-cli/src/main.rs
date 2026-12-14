// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks` - the client of a running `ks-printer`
//! (`docs/binaries-proposal.md` section 6; `client.rs`, the interactive
//! session `console.rs`):
//!
//! ```text
//! ks [--socket SOCK] COMMAND ...     (`ks --help` lists the commands, `cli.rs`)
//! ks [--socket SOCK] console         interactive session
//! ks [--socket SOCK] tui             full-screen session (`tui.rs`)
//! ```
//!
//! The device-level commands (identify, endpoint calls, drivers, bench,
//! bootloader, device listing) are `ks-device` (section 7).
//!
//! The standalone path that drove a whole printer in this process
//! (`ks --config FILE ...`) was removed in slice 6 (user decision
//! 2026-12-03); `--config` is refused with a hint to `ks-printer`.
#![forbid(unsafe_code)]
// Output goes through `writeln!` on a stream (kiseki-term): `println!` panics
// on a closed pipe or a hangup.
#![warn(clippy::print_stdout, clippy::print_stderr)]

mod cli;
mod client;
mod console;
mod editor;
mod monitor_cmd;
mod monitor_tui;
#[cfg(test)]
mod monitor_tui_render_test;
mod term;
#[cfg(test)]
mod tests_client;
mod tui;

/// Device-level commands that moved to `ks-device` (slice 4 of
/// `docs/binaries-proposal.md`): the name of a removed command (found in
/// any argument position) or a link option.
const MOVED: &[&str] = &[
    "identify",
    "bootloader",
    "clock",
    "move",
    "motor",
    "host-timeout",
    "driver",
    "halt",
    "led",
    "fan",
    "clear-fault",
    "tick-bench",
    "call",
    "board",
    "devices",
    "home-sim",
    "sync-toggle",
    "--serial",
    "--can",
    "--schema-dir",
];

/// The refusal of the removed standalone path (slice 6).
const CONFIG_GONE: &str = "ks: --config is gone: ks is the client of a running \
ks-printer. Drive a printer from its config with ks-printer: \
`ks-printer check|run|exec --config CONFIG [--sim] ...` for one command, or `ks-printer serve --config CONFIG` \
as the daemon, then `ks console`.";

/// The arguments without `--socket X` / `--socket=X` (ks-device has no such
/// option).
fn without_socket(args: &[String]) -> Vec<&str> {
    let mut out = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--socket" {
            it.next();
        } else if !a.starts_with("--socket=") {
            out.push(a.as_str());
        }
    }
    out
}

fn main() -> std::process::ExitCode {
    use std::io::Write as _;
    match real_main() {
        Ok(code) => std::process::ExitCode::from(code),
        Err(e) => {
            let _ = writeln!(
                kiseki_term::stderr(),
                "{}: {e}",
                kiseki_term::failure("error")
            );
            std::process::ExitCode::FAILURE
        }
    }
}

fn real_main() -> Result<u8, Box<dyn std::error::Error>> {
    use std::io::Write as _;
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--config") {
        let _ = writeln!(std::io::stderr(), "{CONFIG_GONE}");
        return Ok(client::EXIT_USAGE);
    }
    // A moved device-level command (not a client word).
    let first = args
        .iter()
        .position(|a| a == "--socket")
        .map_or(0, |i| i + 2);
    let word = args.get(first).map(String::as_str).unwrap_or("");
    if !client::COMMANDS.contains(&word)
        && let Some(m) = args.iter().find(|a| MOVED.contains(&a.as_str()))
    {
        let _ = writeln!(
            std::io::stderr(),
            "ks: `{m}` is a device-level command and moved to `ks-device`; \
             run `ks-device {}`",
            without_socket(&args).join(" ")
        );
        return Ok(client::EXIT_USAGE);
    }
    match client::main(&args, &mut std::io::stdout()) {
        Ok(code) => Ok(code),
        Err(e) => {
            // The daemon's error text may quote client text.
            let _ = writeln!(
                std::io::stderr(),
                "error: {}",
                kiseki_api::text::escape_controls(&e.to_string())
            );
            Ok(e.code)
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_moved_hint_drops_the_socket() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            super::without_socket(&a(&["--socket", "S", "identify"])),
            ["identify"]
        );
        assert_eq!(
            super::without_socket(&a(&["--socket=S", "led", "info"])),
            ["led", "info"]
        );
    }
}
