// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Run a simulated device on a real transport.
//!
//! ```text
//! kiseki-sim [--id <device-id>] --can <ifname> [--tx-id 0x101 --rx-id 0x100]   (feature socketcan)
//! kiseki-sim [--id <device-id>] --pty                                           (feature serial)
//! ```
//! `--id` sets the device id it reports (default `sim`; 1 to 20
//! characters of a-z, 0-9, -). On CAN it boots without a node id and
//! answers discovery, as CAN firmware does; with `--tx-id`/`--rx-id` it
//! uses that fixed id pair instead.
//! `--pty` creates a pseudo-terminal, prints its path and serves the device
//! there with the stream framing, as a USB serial device would; point
//! `kiseki-device --serial <path>` at it.
#![forbid(unsafe_code)]

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let mut cfg = kiseki_sim::SimConfig::default();
    if let Some(id) = args
        .iter()
        .position(|a| a == "--id")
        .and_then(|i| args.get(i + 1))
    {
        cfg.device_id =
            kiseki_proto::identity::parse_device_id(id).map_err(|e| format!("--id {id}: {e}"))?;
        cfg.unique_id = format!("kiseki-sim-{id}").into_bytes();
    }
    if args.iter().any(|a| a == "--pty") {
        cfg.link = kiseki_proto::LinkKind::Usb;
        return pty(cfg);
    }
    cfg.link = kiseki_proto::LinkKind::Can;
    can(&args, cfg)
}

#[cfg(feature = "serial")]
fn pty(cfg: kiseki_sim::SimConfig) -> Result<(), Box<dyn std::error::Error>> {
    let sim = kiseki_sim::spawn_pty(cfg)?;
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
fn pty(_cfg: kiseki_sim::SimConfig) -> Result<(), Box<dyn std::error::Error>> {
    Err("--pty needs the serial feature".into())
}

#[cfg(feature = "socketcan")]
fn can(args: &[String], cfg: kiseki_sim::SimConfig) -> Result<(), Box<dyn std::error::Error>> {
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
    if !args.iter().any(|a| a == "--tx-id" || a == "--rx-id") {
        eprintln!(
            "kiseki-sim `{}` on {ifname} (discovery; Ctrl-C to stop)",
            cfg.device_id
        );
        let h = kiseki_sim::spawn_can(SocketCanIo::open_device(&ifname)?, cfg);
        loop {
            kiseki_time::Clock::real().sleep(std::time::Duration::from_millis(200));
            if h.is_finished() {
                return Ok(h.stop()?);
            }
        }
    }
    let link = CanLink::new(
        SocketCanIo::open_device(&ifname)?,
        parse(get("--tx-id", "0x101"))?,
        parse(get("--rx-id", "0x100"))?,
    );
    let stop = std::sync::atomic::AtomicBool::new(false);
    eprintln!("kiseki-sim on {ifname}");
    kiseki_sim::run(link, cfg, Default::default(), &stop)?;
    Ok(())
}

#[cfg(not(feature = "socketcan"))]
fn can(_args: &[String], _cfg: kiseki_sim::SimConfig) -> Result<(), Box<dyn std::error::Error>> {
    Err("--can needs the socketcan feature (or use --pty with the serial feature)".into())
}
