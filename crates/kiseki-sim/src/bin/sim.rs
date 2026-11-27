// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Run a simulated device on a real transport.
//!
//! ```text
//! kiseki-sim --can <ifname> [--tx-id 0x101 --rx-id 0x100]   (feature socketcan)
//! kiseki-sim --pty                                           (feature serial)
//! ```
//! `--pty` creates a pseudo-terminal, prints its path and serves the device
//! there with the stream framing, as a USB serial device would; point
//! `kiseki-cli --serial <path>` at it.
#![forbid(unsafe_code)]

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--pty") {
        return pty();
    }
    can(&args)
}

#[cfg(feature = "serial")]
fn pty() -> Result<(), Box<dyn std::error::Error>> {
    let sim = kiseki_sim::spawn_pty(kiseki_sim::SimConfig::default())?;
    println!("{}", sim.path);
    eprintln!("kiseki-sim on {} (Ctrl-C to stop)", sim.path);
    // Runs until the process is killed, or the simulator thread fails.
    let kiseki_sim::PtySim { handle, .. } = sim;
    loop {
        kiseki_time::Clock::real().sleep(std::time::Duration::from_millis(200));
        if handle.is_finished() {
            return Ok(handle.stop()?);
        }
    }
}

#[cfg(not(feature = "serial"))]
fn pty() -> Result<(), Box<dyn std::error::Error>> {
    Err("--pty needs the serial feature".into())
}

#[cfg(feature = "socketcan")]
fn can(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    use kiseki_link::{canlink::CanLink, socketcan_io::SocketCanIo};
    let get = |flag: &str, def: &str| -> String {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
            .unwrap_or_else(|| def.into())
    };
    let parse = |s: String| u32::from_str_radix(s.trim_start_matches("0x"), 16);
    let ifname = get("--can", "vcan0");
    let link = CanLink::new(
        SocketCanIo::open(&ifname)?,
        parse(get("--tx-id", "0x101"))?,
        parse(get("--rx-id", "0x100"))?,
    );
    let stop = std::sync::atomic::AtomicBool::new(false);
    eprintln!("kiseki-sim on {ifname}");
    kiseki_sim::run(
        link,
        kiseki_sim::SimConfig::default(),
        Default::default(),
        &stop,
    )?;
    Ok(())
}

#[cfg(not(feature = "socketcan"))]
fn can(_args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    Err("--can needs the socketcan feature (or use --pty with the serial feature)".into())
}
