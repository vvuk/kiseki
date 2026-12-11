// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A device that bridges a CAN bus (`bridge "can" interface="can0"`,
//! `docs/can-bridge-proposal.md`): before discovery on the bridged
//! interface the host waits for the interface to exist and be up, and
//! checks that it belongs to the bridging device by the strings of its USB
//! device (manufacturer `Kiseki`, serial = the device id), never by the
//! VID:PID. The interface is seen through [`NetProbe`]: sysfs on a real
//! host ([`SysfsNet`]), the simulator's model in a simulated printer.

use crate::MachineError;
use kiseki_config::{DeviceConfig, PrinterConfig, Transport};
use kiseki_link::BlockingLink;
use kiseki_link::owner::{NetInterface, UsbStrings};
use kiseki_time::Clock;
use std::path::PathBuf;
use std::time::Duration;

/// How long bring-up waits for a bridged interface to exist and be up
/// (PROPOSED in the design; a Manta enumerates its CDC and gs_usb
/// interfaces together, the OS then brings the interface up).
pub const BRIDGE_WAIT: Duration = Duration::from_secs(5);

/// How often the interface is looked at while waiting.
pub const BRIDGE_POLL: Duration = Duration::from_millis(100);

/// Where the user guide describes the bridge's host setup (named in the
/// errors).
pub const BRIDGE_SETUP_DOC: &str =
    "docs/user/03-printer-configuration.md, \"A mainboard as the CAN adapter\"";

/// How bring-up sees a network interface.
pub trait NetProbe {
    /// The interface `iface` now.
    fn interface(&self, iface: &str) -> NetInterface;
}

/// The real host's interfaces, from sysfs (`<sys>/class/net`).
#[derive(Clone, Debug)]
pub struct SysfsNet {
    /// The sysfs root (`/sys`; a fake tree in tests).
    pub sys: PathBuf,
}

impl NetProbe for SysfsNet {
    fn interface(&self, iface: &str) -> NetInterface {
        kiseki_link::owner::net_interface(&self.sys, iface)
    }
}

/// Why a bridged interface is not usable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BridgeProblem {
    /// It did not appear within the wait.
    Absent,
    /// It exists, belongs to the bridging device, and is down.
    Down,
    /// It belongs to another USB device (a candleLight with the same
    /// VID:PID, another firmware's bridge, another Kiseki board).
    Foreign(UsbStrings),
    /// No USB device is behind it (`vcan`, an SPI controller).
    NotUsb,
}

/// The bridging device of `iface` in `cfg`, if one bridges it: (index,
/// device).
pub fn bridging_device<'a>(
    cfg: &'a PrinterConfig,
    iface: &str,
) -> Option<(usize, &'a DeviceConfig)> {
    cfg.devices
        .iter()
        .enumerate()
        .find(|(_, d)| d.bridge.as_ref().is_some_and(|b| b.interface == iface))
}

/// The device ids the bridging device's USB serial may carry: its
/// configured `id=` or, on a `path=` link without one, the ids of the board
/// behind the node (sysfs and by-id, nothing opened); empty: any Kiseki
/// device is accepted (a simulated device's id is checked by identify). An
/// empty list on a real host needs a USB tty sysfs cannot map; a wrong
/// Kiseki bridge accepted then is still caught, as discovery on it does
/// not find the toolheads' ids.
pub fn bridge_ids(d: &DeviceConfig) -> Vec<String> {
    match (&d.link.device_id, &d.link.transport) {
        (Some(id), _) => vec![id.clone()],
        (None, Transport::Serial { path }) => {
            kiseki_link::owner::usb_ids_of_node(&kiseki_link::owner::identity_roots(), path)
        }
        _ => Vec::new(),
    }
}

/// Wait up to `wait` (in `clock`'s time) for `iface` to exist and be up,
/// checking as soon as it exists that its USB device is a Kiseki device
/// with one of `ids` as its serial (any id when `ids` is empty). A foreign
/// owner is refused at once (waiting does not change it). During a udev
/// rename a kernel name (`can0`) can briefly be another adapter's; the
/// user guide gives two-adapter setups names of their own, which never
/// collide with kernel names. If that shows up on hardware: keep polling
/// on a foreign owner and report it only at the deadline.
pub fn wait_interface(
    probe: &dyn NetProbe,
    clock: &Clock,
    iface: &str,
    ids: &[String],
    wait: Duration,
) -> Result<(), BridgeProblem> {
    let deadline = clock.now() + wait;
    loop {
        let n = probe.interface(iface);
        if n.present {
            match &n.usb {
                None => return Err(BridgeProblem::NotUsb),
                Some(u) => match u.kiseki_id() {
                    Some(id) if ids.is_empty() || ids.iter().any(|i| i == id) => {}
                    _ => return Err(BridgeProblem::Foreign(u.clone())),
                },
            }
            if n.up {
                return Ok(());
            }
        }
        if clock.now() >= deadline {
            return Err(if n.present {
                BridgeProblem::Down
            } else {
                BridgeProblem::Absent
            });
        }
        clock.sleep(BRIDGE_POLL);
    }
}

/// What identify says of the bridging device (index `idx` of `cfg`) over
/// its open `link`, when that explains a missing interface: no answer, a
/// wrong id, or an image not built for the config (a plain image has no
/// bridge: its build hash lacks the `can-bridge` option). `None`: it
/// answered as the config expects. Identify only: nothing on the device
/// changes (its latched faults stay for the machine bring-up to report).
pub fn diagnose_bridging<L>(cfg: &PrinterConfig, idx: usize, link: L) -> Option<String>
where
    L: BlockingLink,
    L::Error: std::fmt::Debug,
{
    let d = &cfg.devices[idx];
    let mut c = kiseki_host::Client::new(link);
    c.timeout = Duration::from_millis(500);
    let info = match c.identify() {
        Ok(i) => i,
        Err(e) => return Some(format!("it does not answer ({e})")),
    };
    if let Some(want) = &d.link.device_id
        && let Some(got) = c.identity()
        && got.device_id.as_str() != want
    {
        return Some(format!(
            "it reports id `{}`, the config expects `{want}`",
            got.device_id
        ));
    }
    // A fault raised while no host listened (a boot-check lockout, where
    // the bridge refuses to start) comes with the next exchange; only a
    // lock-out is named (a latched fault stays latched on the device and is
    // reported by the machine bring-up, which clears it).
    let _ = c.pump(Duration::from_millis(50));
    let held = c.drain_events().into_iter().rev().find_map(|e| match e {
        kiseki_host::Event::Fault(f) => crate::lock_out_cause(&f).map(|why| (f, why)),
        _ => None,
    });
    if let Some((f, why)) = held {
        return Some(format!(
            "it is locked out until reset ({why}; {:?}), and a locked-out bridge stays off the bus",
            f.code
        ));
    }
    let build = cfg.expected_build(idx);
    if info.board_hash != build.hash {
        return Some(crate::devices::board_mismatch_error(
            &d.name,
            &crate::devices::board_mismatch_why(
                &build,
                info.board_hash,
                &d.board.id,
                &d.board_file.display().to_string(),
                &d.link.name,
                &crate::devices::known_boards(cfg),
            ),
        ));
    }
    None
}

/// The bring-up gate of CAN interface `iface`, shared by the real and the
/// simulated bring-up (only the probe and the links differ): when a device
/// of `cfg` bridges `iface`, wait for the interface and check that it is
/// that device's ([`wait_interface`]); when it is absent or down, take the
/// bridging device's open link (`take_link(index)`, `None`: not open) and
/// ask it why ([`diagnose_bridging`]), and fail with [`bridge_error`] for
/// the devices on `iface`. `Ok` at once when nothing bridges `iface` (no
/// wait, no look at the probe).
pub fn gate_bridged(
    cfg: &PrinterConfig,
    iface: &str,
    probe: &dyn NetProbe,
    clock: &Clock,
    take_link: impl FnOnce(usize) -> Option<crate::MachineLink>,
) -> Result<(), MachineError> {
    let Some((bi, bd)) = bridging_device(cfg, iface) else {
        return Ok(());
    };
    let ids = bridge_ids(bd);
    let Err(p) = wait_interface(probe, clock, iface, &ids, BRIDGE_WAIT) else {
        return Ok(());
    };
    let diag = match p {
        BridgeProblem::Absent | BridgeProblem::Down => {
            take_link(bi).and_then(|l| diagnose_machine_link(cfg, bi, l))
        }
        BridgeProblem::Foreign(_) | BridgeProblem::NotUsb => None,
    };
    let want = crate::devices::can_wanted(cfg, iface);
    let users: Vec<&str> = want.iter().map(|w| w.1).collect();
    Err(bridge_error(
        &users,
        iface,
        bd,
        &p,
        diag.as_deref(),
        BRIDGE_WAIT,
    ))
}

/// [`diagnose_bridging`] over whichever kind of link the bridging device
/// has.
fn diagnose_machine_link(
    cfg: &PrinterConfig,
    idx: usize,
    link: crate::MachineLink,
) -> Option<String> {
    use crate::MachineLink as M;
    match link {
        M::Mem(l) => diagnose_bridging(cfg, idx, l),
        M::Virtual(l) => diagnose_bridging(cfg, idx, l),
        M::Serial(l) => diagnose_bridging(cfg, idx, l),
        M::MemCan(l) => diagnose_bridging(cfg, idx, l),
        #[cfg(target_os = "linux")]
        M::Can(l) => diagnose_bridging(cfg, idx, l),
    }
}

/// The bring-up error of a bridged interface that is not usable, for the
/// devices `users` on it: `problem`, and `diagnosis` of the bridging device
/// `bridging` ([`diagnose_bridging`]), which, when it found a fault, is
/// named first as the cause.
pub fn bridge_error(
    users: &[&str],
    iface: &str,
    bridging: &DeviceConfig,
    problem: &BridgeProblem,
    diagnosis: Option<&str>,
    wait: Duration,
) -> MachineError {
    let b = &bridging.name;
    let id = bridging
        .link
        .device_id
        .as_deref()
        .map_or(String::new(), |i| format!(" (Kiseki device `{i}`)"));
    let msg = match (problem, diagnosis) {
        (BridgeProblem::Foreign(u), _) => format!(
            "CAN interface `{iface}` belongs to another USB device ({u}), not to device `{b}`{id}, \
             whose bridge the config says it is. With two CAN adapters, name each interface by its \
             USB serial and give the config the bridge's (see {BRIDGE_SETUP_DOC})"
        ),
        (BridgeProblem::NotUsb, _) => format!(
            "CAN interface `{iface}` has no USB device behind it, so it is not the bridge of device \
             `{b}`{id} (see {BRIDGE_SETUP_DOC})"
        ),
        (_, Some(cause)) => format!(
            "bridging device `{b}` failed bring-up: {cause}; CAN interface `{iface}` not available"
        ),
        (BridgeProblem::Absent, None) => format!(
            "CAN interface `{iface}`, the bridge of device `{b}`{id}, did not appear within {} s \
             although `{b}` answers: is its image built with its `bridge` node (`cargo build-fw \
             <printer config> --device {b}`)? See {BRIDGE_SETUP_DOC}",
            wait.as_secs()
        ),
        (BridgeProblem::Down, None) => format!(
            "CAN interface `{iface}`, the bridge of device `{b}`{id}, is present but down after {} s: \
             the OS brings it up at the bus's bit rate (the systemd-networkd setup in \
             {BRIDGE_SETUP_DOC}); if that is in place, `{b}` may refuse to start it (a boot-check \
             lockout keeps the bridge off the bus: start the machine without the bridged devices, \
             or ask `{b}` with `kiseki-device`, to see its faults)",
            wait.as_secs()
        ),
    };
    MachineError::Open {
        device: users.join("`, `"),
        link: format!("CAN {iface}"),
        msg,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// A probe whose interface appears at a given time.
    struct Fake {
        clock: Clock,
        appear: Option<std::time::Instant>,
        up: bool,
        usb: Option<UsbStrings>,
        looks: Arc<Mutex<u32>>,
    }

    impl NetProbe for Fake {
        fn interface(&self, _: &str) -> NetInterface {
            *self.looks.lock().unwrap() += 1;
            let present = self.appear.is_some_and(|t| self.clock.now() >= t);
            NetInterface {
                present,
                up: present && self.up,
                usb: present.then(|| self.usb.clone()).flatten(),
            }
        }
    }

    fn kiseki(serial: &str) -> Option<UsbStrings> {
        Some(UsbStrings {
            manufacturer: "Kiseki".into(),
            product: "Kiseki device".into(),
            serial: serial.into(),
        })
    }

    fn fake(clock: &Clock, after: Option<u64>, up: bool, usb: Option<UsbStrings>) -> Fake {
        Fake {
            clock: clock.clone(),
            appear: after.map(|ms| clock.now() + Duration::from_millis(ms)),
            up,
            usb,
            looks: Arc::default(),
        }
    }

    #[test]
    fn waits_for_the_interface_in_virtual_time() {
        let clock = kiseki_time::World::new(1);
        let ids = vec!["manta".to_string()];
        let t0 = clock.now();
        let p = fake(&clock, Some(1_250), true, kiseki("manta"));
        assert_eq!(
            wait_interface(&p, &clock, "can0", &ids, BRIDGE_WAIT),
            Ok(())
        );
        let took = clock.now() - t0;
        assert!(
            took >= Duration::from_millis(1_250) && took < Duration::from_millis(1_400),
            "{took:?}"
        );
        // Never appears: the whole wait, then Absent.
        let t0 = clock.now();
        let p = fake(&clock, None, true, kiseki("manta"));
        assert_eq!(
            wait_interface(&p, &clock, "can0", &ids, BRIDGE_WAIT),
            Err(BridgeProblem::Absent)
        );
        assert!(clock.now() - t0 >= BRIDGE_WAIT);
        // Present and down.
        let p = fake(&clock, Some(0), false, kiseki("manta"));
        assert_eq!(
            wait_interface(&p, &clock, "can0", &ids, BRIDGE_WAIT),
            Err(BridgeProblem::Down)
        );
        // Another device's: refused at once, by its strings.
        let t0 = clock.now();
        let other = UsbStrings {
            manufacturer: "bytewerk".into(),
            product: "candleLight USB to CAN adapter".into(),
            serial: "003C00435141".into(),
        };
        let p = fake(&clock, Some(0), true, Some(other.clone()));
        assert_eq!(
            wait_interface(&p, &clock, "can0", &ids, BRIDGE_WAIT),
            Err(BridgeProblem::Foreign(other))
        );
        assert_eq!(clock.now(), t0);
        // Another Kiseki board's bridge.
        let p = fake(&clock, Some(0), true, kiseki("octopus"));
        assert!(matches!(
            wait_interface(&p, &clock, "can0", &ids, BRIDGE_WAIT),
            Err(BridgeProblem::Foreign(_))
        ));
        // No USB device behind it.
        let p = fake(&clock, Some(0), true, None);
        assert_eq!(
            wait_interface(&p, &clock, "can0", &ids, BRIDGE_WAIT),
            Err(BridgeProblem::NotUsb)
        );
        // No id to compare (a `path=` link of an unknown board): any Kiseki.
        let p = fake(&clock, Some(0), true, kiseki("octopus"));
        assert_eq!(wait_interface(&p, &clock, "can0", &[], BRIDGE_WAIT), Ok(()));
    }

    #[test]
    fn the_real_probe_reads_sysfs() {
        let d = std::env::temp_dir().join(format!("kiseki-bridge-sysfs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let dev = d.join("devices/usb1/1-1");
        let net = dev.join("1-1:1.0/net/can0");
        std::fs::create_dir_all(&net).unwrap();
        for (f, v) in [
            ("idVendor", "1d50"),
            ("manufacturer", "Kiseki"),
            ("product", "Kiseki device"),
            ("serial", "manta"),
        ] {
            std::fs::write(dev.join(f), format!("{v}\n")).unwrap();
        }
        std::fs::write(net.join("flags"), "0x1\n").unwrap();
        std::os::unix::fs::symlink("../../../1-1:1.0", net.join("device")).unwrap();
        std::fs::create_dir_all(d.join("class/net")).unwrap();
        std::os::unix::fs::symlink(
            "../../devices/usb1/1-1/1-1:1.0/net/can0",
            d.join("class/net/can0"),
        )
        .unwrap();
        let p = SysfsNet { sys: d.clone() };
        let clock = kiseki_time::World::new(1);
        assert_eq!(
            wait_interface(&p, &clock, "can0", &["manta".into()], BRIDGE_WAIT),
            Ok(())
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
