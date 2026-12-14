// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-moonraker`: serve a Moonraker-compatible API in front of a running
//! `ks-printer`, so that Fluidd or Mainsail can drive a Kiseki printer
//! (`docs/moonraker-shim-proposal.md`, `docs/user/13-moonraker-shim.md`).
// A real-time process from end to end (real sockets, the system clock):
// it never takes part in a virtual world, so its waits are not
// `kiseki-time`'s. The same reason as the library's.
#![allow(clippy::disallowed_methods)]

use kiseki_moonraker::options::Parsed;
use kiseki_moonraker::{Options, Shim, server};

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opts = match Options::parse(&args) {
        Ok(Parsed::Run(o)) => *o,
        Ok(Parsed::Print(text)) => {
            print!("{text}");
            return std::process::ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("ks-moonraker: {e}");
            return std::process::ExitCode::from(64);
        }
    };
    let listen = opts.listen.clone();
    let socket = opts
        .socket
        .clone()
        .unwrap_or_default()
        .display()
        .to_string();
    let shim = Shim::new(opts);
    let bound = match server::start(&shim) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("ks-moonraker: {listen}: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    println!("ks-moonraker: serving http://{bound} (daemon socket {socket})");
    // The listener and the daemon's reader thread do the work; this
    // thread only keeps the process alive.
    while !shim.stopping() {
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    std::process::ExitCode::SUCCESS
}
