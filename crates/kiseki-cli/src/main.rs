// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-cli` - the client of a running `kiseki-printer`
//! (`docs/binaries-proposal.md` section 6; `client.rs`, the interactive
//! session `console.rs`):
//!
//! ```text
//! kiseki-cli [--socket SOCK] COMMAND ...     (`kiseki-cli help` lists the commands)
//! kiseki-cli [--socket SOCK] console         interactive session
//! kiseki-cli [--socket SOCK] tui             full-screen session (`tui.rs`)
//! ```
//!
//! The device-level commands (identify, endpoint calls, drivers, bench,
//! bootloader, device listing) are `kiseki-device` (section 7).
//!
//! The standalone path that drove a whole printer in this process
//! (`kiseki-cli --config FILE ...`) was removed in slice 6 (user decision
//! 2026-12-03); `--config` is refused with a hint to `kiseki-printer`.
#![forbid(unsafe_code)]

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

/// Device-level commands that moved to `kiseki-device` (slice 4 of
/// `docs/binaries-proposal.md`): the name of a removed command (found in
/// any argument position) or a link option.
const MOVED: &[&str] = &[
    "identify",
    "bootloader",
    "clock",
    "stream",
    "move",
    "motor",
    "host-timeout",
    "driver",
    "halt",
    "led",
    "fan",
    "clear-fault",
    "bench",
    "call",
    "board",
    "devices",
    "home-sim",
    "sync-toggle",
    "--serial",
    "--can",
    "--sim-bench",
    "--schema-dir",
];

/// The refusal of the removed standalone path (slice 6).
const CONFIG_GONE: &str = "kiseki-cli: --config is gone: kiseki-cli is the client of a running \
kiseki-printer. Drive a printer from its config with kiseki-printer: \
`kiseki-printer --config FILE [--sim] check | run FILE | exec LINE... | exec --file FILE --stats` \
for one command, or `kiseki-printer --config FILE` as the daemon, then `kiseki-cli console`.";

fn main() -> std::process::ExitCode {
    match real_main() {
        Ok(code) => std::process::ExitCode::from(code),
        Err(e) => {
            eprintln!("error: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn real_main() -> Result<u8, Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--config") {
        eprintln!("{CONFIG_GONE}");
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
        eprintln!(
            "kiseki-cli: `{m}` is a device-level command and moved to `kiseki-device`; \
             run `kiseki-device {}`",
            args.join(" ")
        );
        return Ok(client::EXIT_USAGE);
    }
    match client::main(&args, &mut std::io::stdout()) {
        Ok(code) => Ok(code),
        Err(e) => {
            // The daemon's error text may quote client text.
            eprintln!(
                "error: {}",
                kiseki_api::text::escape_controls(&e.to_string())
            );
            Ok(e.code)
        }
    }
}
