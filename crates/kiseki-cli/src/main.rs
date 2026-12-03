// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-cli` - the printer client and, for now, the standalone path.
//!
//! The device-level commands (identify, endpoint calls, drivers, bench,
//! bootloader, device listing, the link options) are `kiseki-device`
//! (`docs/binaries-proposal.md` section 7).
//!
//! Whole printer from a printer config (see `machine_cmd.rs`):
//!
//! ```text
//! kiseki-cli --config FILE [--board-dir DIR]... [--include-dir DIR]... config
//! kiseki-cli --config FILE [--sim [--pty] [--sim-start X,Y,Z]] [--force-can-reset] machine [CMD; CMD; ...]
//! kiseki-cli --config FILE [--sim [--pty]] gcode FILE|-
//! kiseki-cli --config FILE [--sim] print FILE            print job: progress, p/r/c keys, Ctrl-C cancels
//! kiseki-cli --daemon [SOCK] status|gcode|home|enable|disable|recover|reconnect|files|print|pause|resume|cancel|estop
//!                                                        client of a running kiseki-printer (`daemon_cmd`)
//! ```
#![forbid(unsafe_code)]

mod daemon_cmd;
mod machine_cmd;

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
    "home",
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
    if args.iter().any(|a| a == "--daemon") {
        // A client of a running kiseki-printer (no device is opened here).
        let code = daemon_cmd::main(&args, &mut std::io::stdout())?;
        if code != 0 {
            std::process::exit(code);
        }
        return Ok(0);
    }
    if args.iter().any(|a| a == "--config") {
        machine_cmd::main(&args)?;
        return Ok(0);
    }
    if let Some(m) = args.iter().find(|a| MOVED.contains(&a.as_str())) {
        eprintln!(
            "kiseki-cli: `{m}` is a device-level command and moved to `kiseki-device`; \
             run `kiseki-device {}`",
            args.join(" ")
        );
        return Ok(64);
    }
    eprintln!(
        "usage: kiseki-cli --config FILE [--sim] config|machine|gcode|print ...\n       \
         kiseki-cli --daemon [SOCK] COMMAND\n(device commands: kiseki-device)"
    );
    Ok(64)
}
