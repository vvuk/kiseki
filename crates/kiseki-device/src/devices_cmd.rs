// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-device devices`: list Kiseki devices and their ids — the tool to
//! find the `id=` for a printer config.
//!
//! ```text
//! kiseki-device devices [--by-id-dir DIR] [--usb-details]
//!                    [--can IFNAME]... [--bitrate N] [--reset [--force]] [--sim-bus N [--sim-busy]]
//! ```
//! * USB: every `/dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if00`
//!   (`-if01` on an image with a CAN bridge), listed by name (the id is in
//!   the name; no port is opened). Then every network interface whose USB
//!   device is a Kiseki device (a mainboard's CAN bridge), found by the USB
//!   strings in sysfs (`/sys/class/net/<if>/device/..`), never the VID:PID. With
//!   `--usb-details` each port is opened and asked for its stable identity
//!   (board hash, firmware, compatibility); a port a running host holds
//!   then fails to open or is disturbed, so only use it with no host
//!   running.
//! * `--can IFNAME` (Linux, SocketCAN): **passive** scan: every device's
//!   id, board hash, firmware compatibility and current node id (or
//!   `-`), read by discovery key; nothing on the bus changes, a running
//!   host is not disturbed. `--reset` first resets every node id (refused
//!   if another host's traffic is seen, unless `--force`).
//! * `--sim-bus N`: the same on an in-memory bus in virtual time with N
//!   simulated devices, the first half of them assigned by an earlier
//!   (simulated) host.

use kiseki_host::can_discovery::{BusScan, DiscoveryOptions, bring_up, passive_scan, reset};
use kiseki_proto::{Identity, PROTOCOL_VERSION, SCHEMA_HASH};
use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

type Res = Result<(), Box<dyn std::error::Error>>;

/// One line about an identity: id, board hash, firmware, compatibility.
pub fn describe(id: &Identity) -> String {
    let compat = if id.schema_hash == SCHEMA_HASH && id.protocol_version == PROTOCOL_VERSION {
        "compatible".to_string()
    } else {
        format!(
            "INCOMPATIBLE (protocol {}, schema {:016x}; host protocol {PROTOCOL_VERSION}, schema {SCHEMA_HASH:016x}): reflash",
            id.protocol_version, id.schema_hash
        )
    };
    format!(
        "id {}  build hash {:016x}  firmware {}  {compat}",
        id.device_id,
        id.build_hash,
        if id.firmware.as_str().is_empty() {
            "?"
        } else {
            id.firmware.as_str()
        }
    )
}

/// The report for one bus scan.
pub fn bus_report(label: &str, s: &BusScan) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{label}: {} device(s)", s.devices.len());
    for d in &s.devices {
        let line = match &d.identity {
            Ok(i) => describe(i),
            Err(e) => format!("no identity: {e}"),
        };
        let node = d.node.map_or("-".to_string(), |n| n.to_string());
        let _ = writeln!(out, "  key {:012x}  node {node:>2}  {line}", d.key);
    }
    for k in &s.collisions {
        let _ = writeln!(
            out,
            "  key {k:012x}  SEVERAL DEVICES share this key (identical UIDs?): not usable"
        );
    }
    for w in &s.warnings {
        let _ = writeln!(out, "  warning: {w}");
    }
    out
}

fn usb(dir: &Path, details: bool) -> String {
    let mut out = String::new();
    let all = match kiseki_machine::devices::try_list_usb_in(dir) {
        Ok(a) => a,
        Err(e) => {
            let _ = writeln!(out, "USB ({}): {e}", dir.display());
            return out;
        }
    };
    let _ = writeln!(out, "USB ({}): {} device(s)", dir.display(), all.len());
    for (id, path) in all {
        if !details {
            let _ = writeln!(out, "  id {id}  {}", path.display());
            continue;
        }
        let line = match kiseki_link::serial::SerialLink::open(&path.to_string_lossy()) {
            Err(e) => format!("id {id}  cannot open: {e}"),
            Ok(l) => {
                let mut c = kiseki_host::Client::new(l);
                c.timeout = Duration::from_millis(500);
                match c.identify_stable() {
                    Ok(i) if i.device_id.as_str() != id => {
                        format!("{}  (USB serial says `{id}`)", describe(&i))
                    }
                    Ok(i) => describe(&i),
                    Err(e) => format!("id {id}  no answer: {e}"),
                }
            }
        };
        let _ = writeln!(out, "  {line}  {}", path.display());
    }
    out
}

/// The CAN bridges of Kiseki devices under the sysfs root `sys`: every
/// network interface whose USB device has manufacturer `Kiseki` (its serial
/// is the device id), up or down. Nothing is opened but sysfs attributes.
fn bridges(sys: &Path) -> String {
    let all = kiseki_link::owner::kiseki_net_interfaces(sys);
    let mut out = String::new();
    if all.is_empty() {
        return out;
    }
    let _ = writeln!(out, "CAN bridges: {} interface(s)", all.len());
    for (iface, id, up) in all {
        let _ = writeln!(
            out,
            "  {iface}  {}  bridge of id {id}",
            if up { "up  " } else { "DOWN" }
        );
    }
    out
}

/// Discovery options for a bus at `bitrate` (default 1 Mbit/s).
pub fn options_for(bitrate: Option<u32>) -> DiscoveryOptions {
    DiscoveryOptions::for_bitrate(
        bitrate.unwrap_or(kiseki_host::can_discovery::DEFAULT_BITRATE),
        kiseki_host::can_discovery::DEVICE_LATENCY,
    )
}

/// Progress output while waiting (stderr).
pub fn progress(m: &str) {
    eprintln!("{m}");
}

/// What `--sim-bus` does.
#[derive(Debug, Clone, Copy, Default)]
pub struct SimBus {
    /// Devices on the bus.
    pub devices: usize,
    /// Reset node ids first.
    pub reset: bool,
    /// Force the reset.
    pub force: bool,
    /// The earlier host is still running (keeps talking to its devices).
    pub busy: bool,
}

/// A virtual-time bus with simulated devices (ids `sim-1`..); the first
/// half assigned by an earlier simulated host, which then stops (or, with
/// `busy`, keeps talking). Passive scan, after a reset if asked.
pub fn sim_bus(o: SimBus) -> Result<String, Box<dyn std::error::Error>> {
    use kiseki_link::membus::MemCanBus;
    let n = o.devices;
    let clock = kiseki_time::World::new(1);
    let bus = MemCanBus::new(&clock, 1);
    bus.set_latency(Duration::from_micros(200), Duration::from_micros(100));
    let spawn = |i: usize| {
        kiseki_sim::spawn_can_virtual(
            bus.endpoint(),
            &clock,
            kiseki_sim::SimConfig {
                device_id: kiseki_proto::DeviceId::new(&format!("sim-{i}")).unwrap_or_default(),
                unique_id: format!("cli-sim-{i}").into_bytes(),
                link: kiseki_proto::LinkKind::Can,
                ..kiseki_sim::SimConfig::default()
            },
        )
    };
    let opts = DiscoveryOptions {
        progress: Some(progress),
        ..options_for(None)
    };
    let half = n.div_ceil(2);
    let mut sims: Vec<kiseki_sim::SimHandle> = (1..=half).map(spawn).collect();
    let (_, mut links) = bring_up(&mut bus.endpoint(), &clock, &opts, false, |node| {
        let (tx, rx) = kiseki_link::can_discovery::node_ids(node);
        Ok(kiseki_link::canlink::CanLink::with_clock(
            bus.endpoint(),
            tx,
            rx,
            clock.clone(),
        ))
    })?;
    // The earlier host: with `busy` it keeps sampling its first device's
    // clock every 250 ms (a faulted host's cadence) until that link fails.
    let other = match (o.busy, links.pop()) {
        (true, Some((_, l))) => {
            let c2 = clock.clone();
            Some(clock.spawn("earlier-host", move || {
                let mut c = kiseki_host::Client::new(l);
                c.timeout = Duration::from_millis(100);
                for _ in 0..200 {
                    if c.request::<kiseki_proto::GetClock>(&()).is_err() {
                        break;
                    }
                    c2.sleep(Duration::from_millis(250));
                }
            })?)
        }
        _ => None,
    };
    drop(links);
    sims.extend((half + 1..=n).map(spawn));
    let mut out = String::new();
    if o.reset {
        let t0 = clock.now();
        match reset(&mut bus.endpoint(), &clock, &opts, o.force) {
            Ok(w) => {
                for w in w {
                    let _ = writeln!(out, "note: {w}");
                }
                let _ = writeln!(
                    out,
                    "node ids reset ({:.0} ms bus time)",
                    clock.elapsed(t0).as_secs_f64() * 1e3
                );
            }
            Err(e) => {
                let _ = writeln!(out, "reset refused: {e}");
            }
        }
    }
    let t0 = clock.now();
    let s = passive_scan(&mut bus.endpoint(), &clock, &opts)?;
    let took = clock.elapsed(t0);
    if let Some(j) = other {
        // Stop the earlier host: its device is reset (forced) or it ends.
        let _ = j.join();
    }
    for h in sims {
        h.stop()?;
    }
    out += &bus_report(
        &format!(
            "simulated CAN bus (passive scan, {:.0} ms bus time)",
            took.as_secs_f64() * 1e3
        ),
        &s,
    );
    Ok(out)
}

#[cfg(target_os = "linux")]
fn can(
    iface: &str,
    do_reset: bool,
    force: bool,
    bitrate: Option<u32>,
) -> Result<String, Box<dyn std::error::Error>> {
    use kiseki_link::socketcan_io::SocketCanIo;
    let clock = kiseki_time::Clock::real();
    let opts = DiscoveryOptions {
        progress: Some(progress),
        ..options_for(bitrate)
    };
    let mut out = String::new();
    let mut io = SocketCanIo::open_discovery(iface)?;
    if do_reset {
        for w in reset(&mut io, &clock, &opts, force)? {
            let _ = writeln!(out, "note: {w}");
        }
        let _ = writeln!(out, "{iface}: node ids reset");
    }
    let s = passive_scan(&mut io, &clock, &opts)?;
    out += &bus_report(&format!("CAN {iface} (passive scan)"), &s);
    Ok(out)
}

#[cfg(not(target_os = "linux"))]
fn can(
    _iface: &str,
    _reset: bool,
    _force: bool,
    _bitrate: Option<u32>,
) -> Result<String, Box<dyn std::error::Error>> {
    Err("--can needs SocketCAN, which is Linux only".into())
}

/// `devices` with its arguments (after the word `devices`).
pub fn main(args: &[String]) -> Res {
    let mut dir = kiseki_machine::devices::USB_BY_ID_DIR.to_string();
    let mut details = false;
    let mut cans = Vec::new();
    let mut sim = None;
    let mut do_reset = false;
    let mut force = false;
    let mut sim_busy = false;
    let mut bitrate = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--by-id-dir" => dir = it.next().ok_or("--by-id-dir DIR")?.clone(),
            "--usb-details" => details = true,
            "--can" => cans.push(it.next().ok_or("--can IFNAME")?.clone()),
            "--reset" => do_reset = true,
            "--force" => force = true,
            "--bitrate" => bitrate = Some(it.next().ok_or("--bitrate N")?.parse::<u32>()?),
            "--sim-bus" => sim = Some(it.next().ok_or("--sim-bus N")?.parse::<usize>()?),
            "--sim-busy" => sim_busy = true,
            o => return Err(format!("devices: unknown argument `{o}`").into()),
        }
    }
    if force && !do_reset {
        return Err("--force only goes with --reset".into());
    }
    if sim.is_none() {
        print!("{}", usb(Path::new(&dir), details));
        print!("{}", bridges(&kiseki_link::owner::identity_roots().sys));
    }
    for c in cans {
        print!("{}", can(&c, do_reset, force, bitrate)?);
    }
    if let Some(n) = sim {
        print!(
            "{}",
            sim_bus(SimBus {
                devices: n,
                reset: do_reset,
                force,
                busy: sim_busy,
            })?
        );
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn sim_bus_passive_shows_assigned_and_unassigned() {
        let r = sim_bus(SimBus {
            devices: 4,
            ..SimBus::default()
        })
        .unwrap();
        println!("{r}");
        assert!(r.contains("4 device(s)"), "{r}");
        for i in 1..=4 {
            assert!(r.contains(&format!("id sim-{i} ")), "{r}");
        }
        assert_eq!(r.matches("  compatible").count(), 4, "{r}");
        assert_eq!(r.matches("node  -").count(), 2, "{r}");
        // Reset right after the earlier host stopped: its devices still
        // count it alive (5 s host-loss timeout), the reset waits.
        let r = sim_bus(SimBus {
            devices: 4,
            reset: true,
            ..SimBus::default()
        })
        .unwrap();
        println!("{r}");
        assert!(r.contains("node ids reset"), "{r}");
        assert_eq!(r.matches("node  -").count(), 4, "{r}");
        // The earlier host is still running: refused; forced: done.
        let r = sim_bus(SimBus {
            devices: 4,
            reset: true,
            busy: true,
            ..SimBus::default()
        })
        .unwrap();
        println!("{r}");
        assert!(r.contains("reset refused"), "{r}");
        assert_eq!(r.matches("node  -").count(), 2, "{r}");
        let r = sim_bus(SimBus {
            devices: 4,
            reset: true,
            busy: true,
            force: true,
        })
        .unwrap();
        assert!(
            r.contains("reset forced") || r.contains("node ids reset"),
            "{r}"
        );
        assert_eq!(r.matches("node  -").count(), 4, "{r}");
    }

    #[test]
    fn incompatible_firmware_is_named() {
        let id = Identity {
            protocol_version: PROTOCOL_VERSION,
            schema_hash: SCHEMA_HASH ^ 1,
            build_hash: 5,
            device_id: kiseki_proto::DeviceId::new("old").unwrap(),
            firmware: kiseki_proto::FirmwareVersion::new("0.0.1").unwrap(),
        };
        let d = describe(&id);
        assert!(
            d.contains("id old") && d.contains("INCOMPATIBLE") && d.contains("reflash"),
            "{d}"
        );
    }

    #[test]
    fn bridges_are_listed_by_their_usb_strings() {
        let d = std::env::temp_dir().join(format!("kiseki-dev-bridges-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for (n, (usbdev, manufacturer, serial, flags)) in [
            ("1-1", "Kiseki", "trident-manta", "0x1"),
            ("1-2", "bytewerk", "003C00435141", "0x1"),
            ("1-3", "Kiseki", "octopus", "0x0"),
        ]
        .into_iter()
        .enumerate()
        {
            let dev = d.join("devices/usb1").join(usbdev);
            let iface = format!("can{n}");
            let net = dev.join(format!("{usbdev}:1.0/net/{iface}"));
            std::fs::create_dir_all(&net).unwrap();
            for (f, v) in [
                ("idVendor", "1d50"),
                ("manufacturer", manufacturer),
                ("serial", serial),
            ] {
                std::fs::write(dev.join(f), format!("{v}\n")).unwrap();
            }
            std::fs::write(net.join("flags"), format!("{flags}\n")).unwrap();
            std::os::unix::fs::symlink(format!("../../../{usbdev}:1.0"), net.join("device"))
                .unwrap();
            std::fs::create_dir_all(d.join("class/net")).unwrap();
            std::os::unix::fs::symlink(
                format!("../../devices/usb1/{usbdev}/{usbdev}:1.0/net/{iface}"),
                d.join("class/net").join(&iface),
            )
            .unwrap();
        }
        let r = bridges(&d);
        println!("{r}");
        assert!(r.contains("CAN bridges: 2 interface(s)"), "{r}");
        assert!(r.contains("can0  up    bridge of id trident-manta"), "{r}");
        assert!(r.contains("can2  DOWN  bridge of id octopus"), "{r}");
        assert!(
            !r.contains("can1"),
            "a candleLight is not a Kiseki bridge: {r}"
        );
        assert_eq!(bridges(&d.join("nothing")), "");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn usb_listing_by_name_and_missing_dir() {
        let r = usb(Path::new("/nonexistent-kiseki-dir"), false);
        assert!(r.contains("0 device(s)"), "{r}");
    }
}
