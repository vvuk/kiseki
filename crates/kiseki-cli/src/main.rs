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
//! ```
//!
//! The device-level commands (identify, endpoint calls, drivers, bench,
//! bootloader, device listing) are `kiseki-device` (section 7).
//!
//! Hidden until slice 6 removes it (user decision 2026-12-03): the
//! standalone path that drives a whole printer in this process
//! (`machine_cmd.rs`; open hardware test procedures use it):
//! `kiseki-cli --config FILE [--sim] config|machine|gcode|print ...`.
#![forbid(unsafe_code)]

mod client;
mod console;
mod machine_cmd;
#[cfg(test)]
mod tests_client;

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
        // The hidden standalone path (slice 6 removes it).
        machine_cmd::main(&args)?;
        return Ok(0);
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
            eprintln!("error: {e}");
            Ok(e.code)
        }
    }
}
