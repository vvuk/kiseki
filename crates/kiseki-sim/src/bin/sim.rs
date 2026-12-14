// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-sim`: run a simulated device on a real transport (a SocketCAN
//! interface, or a pseudo-terminal with the `serial` feature), so a host
//! program can talk to it as to hardware. `ks-sim --help` lists the options.
//!
//! On CAN it boots without a node id and answers discovery, as CAN firmware
//! does; with `--tx-id`/`--rx-id` it uses that fixed id pair instead (for
//! `ks-device --can-fixed-ids`). `--pty` creates a pseudo-terminal, prints
//! its path and serves the device there with the stream framing, as a USB
//! serial device would; point `ks-device --serial <path>` at it.
#![forbid(unsafe_code)]

use clap::Parser;

const ABOUT: &str = "Run a simulated Kiseki device on a real transport (SocketCAN or a pty)";

const LONG_ABOUT: &str = "\
Run a simulated Kiseki device (the firmware core on a simulated clock) on a real transport, \
so a host program talks to it as to hardware. On CAN (the default, Linux only) it boots \
without a node id and answers discovery, as CAN firmware does; with --tx-id or --rx-id it \
uses that fixed id pair instead (point ks-device --can-fixed-ids at it). With --pty (feature \
serial) it creates a pseudo-terminal, prints its path on stdout and serves the device there \
with the stream framing, as a USB serial device would. Runs until stopped with Ctrl-C.";

const AFTER_HELP: &str = "\
Examples:
  ks-sim --can vcan0                                 discovery on a virtual CAN interface
  ks-sim --id sim-2 --can vcan0                      a second device, another id
  ks-sim --can vcan0 --tx-id 0x101 --rx-id 0x100     the fixed node-0 pair
  ks-sim --pty                                       prints /dev/pts/N, for ks-device --serial";

/// A hexadecimal CAN id, with or without `0x`.
fn can_id(s: &str) -> Result<u32, String> {
    u32::from_str_radix(s.trim_start_matches("0x"), 16).map_err(|e| e.to_string())
}

/// The command line of `ks-sim`.
#[derive(Parser, Debug)]
#[command(name = "ks-sim", version, about = ABOUT, long_about = LONG_ABOUT, after_help = AFTER_HELP, max_term_width = 100)]
struct Cli {
    /// The device id it reports (1 to 20 characters of a-z, 0-9, -).
    #[arg(
        long,
        value_name = "DEVICE-ID",
        default_value = "sim",
        help_heading = "Device"
    )]
    id: String,
    /// SocketCAN interface to serve the device on (Linux).
    #[arg(
        long,
        value_name = "IFNAME",
        default_value = "vcan0",
        conflicts_with = "pty",
        help_heading = "Transport"
    )]
    can: String,
    /// With --can: the CAN id the device sends on (hex), a fixed id pair instead of discovery.
    #[arg(
        long,
        value_name = "ID",
        value_parser = can_id,
        conflicts_with = "pty",
        help_heading = "Transport"
    )]
    tx_id: Option<u32>,
    /// With --can: the CAN id the device receives on (hex); the pair defaults to 0x101 / 0x100.
    #[arg(
        long,
        value_name = "ID",
        value_parser = can_id,
        conflicts_with = "pty",
        help_heading = "Transport"
    )]
    rx_id: Option<u32>,
    /// Serve the device on a new pseudo-terminal and print its path (needs the serial feature).
    #[arg(long, help_heading = "Transport")]
    pty: bool,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    let mut cfg = kiseki_sim::SimConfig::default();
    let id = &cli.id;
    cfg.device_id =
        kiseki_proto::identity::parse_device_id(id).map_err(|e| format!("--id {id}: {e}"))?;
    cfg.unique_id = format!("kiseki-sim-{id}").into_bytes();
    if cli.pty {
        cfg.link = kiseki_proto::LinkKind::Usb;
        return pty(cfg);
    }
    cfg.link = kiseki_proto::LinkKind::Can;
    can(&cli, cfg)
}

#[cfg(feature = "serial")]
fn pty(cfg: kiseki_sim::SimConfig) -> Result<(), Box<dyn std::error::Error>> {
    let sim = kiseki_sim::spawn_pty(cfg)?;
    println!("{}", sim.path);
    eprintln!("ks-sim on {} (Ctrl-C to stop)", sim.path);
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

#[cfg(target_os = "linux")]
fn can(cli: &Cli, cfg: kiseki_sim::SimConfig) -> Result<(), Box<dyn std::error::Error>> {
    use kiseki_link::{canlink::CanLink, socketcan_io::SocketCanIo};
    let ifname = &cli.can;
    if cli.tx_id.is_none() && cli.rx_id.is_none() {
        eprintln!(
            "ks-sim `{}` on {ifname} (discovery; Ctrl-C to stop)",
            cfg.device_id
        );
        let h = kiseki_sim::spawn_can(SocketCanIo::open_device(ifname)?, cfg);
        loop {
            kiseki_time::Clock::real().sleep(std::time::Duration::from_millis(200));
            if h.is_finished() {
                return Ok(h.stop()?);
            }
        }
    }
    let link = CanLink::new(
        SocketCanIo::open_device(ifname)?,
        cli.tx_id.unwrap_or(0x101),
        cli.rx_id.unwrap_or(0x100),
    );
    let stop = std::sync::atomic::AtomicBool::new(false);
    eprintln!("ks-sim on {ifname}");
    kiseki_sim::run(link, cfg, Default::default(), &stop)?;
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn can(_cli: &Cli, _cfg: kiseki_sim::SimConfig) -> Result<(), Box<dyn std::error::Error>> {
    Err("--can needs SocketCAN (Linux only); use --pty with the serial feature".into())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn the_command_line_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn the_options_parse() {
        let c = Cli::try_parse_from(["ks-sim"]).unwrap();
        assert_eq!(
            (c.id.as_str(), c.can.as_str(), c.pty),
            ("sim", "vcan0", false)
        );
        let c = Cli::try_parse_from(["ks-sim", "--id", "a-1", "--can", "can1", "--tx-id", "0x101"])
            .unwrap();
        assert_eq!(
            (c.id.as_str(), c.can.as_str(), c.tx_id, c.rx_id),
            ("a-1", "can1", Some(0x101), None)
        );
        assert!(Cli::try_parse_from(["ks-sim", "--pty"]).unwrap().pty);
        assert!(Cli::try_parse_from(["ks-sim", "--pty", "--can", "x"]).is_err());
        assert!(Cli::try_parse_from(["ks-sim", "--tx-id", "zz"]).is_err());
        assert!(Cli::try_parse_from(["ks-sim", "stray"]).is_err());
    }
}
