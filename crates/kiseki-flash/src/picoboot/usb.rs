// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The RP2040 boot device on this host: found in sysfs by its USB ids
//! (`2e8a:0003`, datasheet table 173 p. 144) and USB port path, its device
//! node checked for access (without opening it), and opened with nusb
//! (pure Rust over Linux usbfs) on the vendor interface of table 174 with
//! its two bulk endpoints (section 2.8.5.3: "You should not rely on
//! endpoint numbers"). This module is the only real USB I/O of the crate;
//! it is not run by the tests (the PICOBOOT client is tested against the
//! simulated ROM).

use super::client::{PicobootUsb, UsbError};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The RP2040 ROM bootloader's USB ids (datasheet table 173).
pub const ROM_USB_ID: (&str, &str) = ("2e8a", "0003");

/// A boot device seen in sysfs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BootDevice {
    /// USB port path (`1-1.3`).
    pub usb_path: String,
    /// Its serial string (the ROM reports the flash's unique id).
    pub serial: String,
    /// Its usbfs node (`/dev/bus/usb/001/007`).
    pub node: PathBuf,
    /// Its bus number and device address (the node's `001`, `007`): the
    /// device that was scanned, which [`open`] must find again.
    pub bus: u32,
    /// See `bus`.
    pub address: u32,
    /// Whether this user may read and write the node (a udev rule).
    pub accessible: bool,
}

fn attr(d: &Path, a: &str) -> String {
    std::fs::read_to_string(d.join(a))
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// Every RP2040 boot device in `<sys>/bus/usb/devices`, with its node
/// under `<dev>/bus/usb`. Sorted by USB path.
pub fn boot_devices(sys: &Path, dev: &Path) -> Vec<BootDevice> {
    let mut v: Vec<BootDevice> = std::fs::read_dir(sys.join("bus/usb/devices"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            if name.contains(':') || name.starts_with("usb") {
                return None;
            }
            let d = e.path();
            let id = (
                attr(&d, "idVendor").to_ascii_lowercase(),
                attr(&d, "idProduct").to_ascii_lowercase(),
            );
            if (id.0.as_str(), id.1.as_str()) != ROM_USB_ID {
                return None;
            }
            let bus: u32 = attr(&d, "busnum").parse().ok()?;
            let num: u32 = attr(&d, "devnum").parse().ok()?;
            let node = dev.join(format!("bus/usb/{bus:03}/{num:03}"));
            let accessible = nix::unistd::access(
                &node,
                nix::unistd::AccessFlags::R_OK | nix::unistd::AccessFlags::W_OK,
            )
            .is_ok();
            Some(BootDevice {
                usb_path: name,
                serial: attr(&d, "serial"),
                node,
                bus,
                address: num,
                accessible,
            })
        })
        .collect();
    v.sort_by(|a, b| a.usb_path.cmp(&b.usb_path));
    v
}

/// The udev rule that gives the user logged in at the machine's seat
/// access to the boot device (`uaccess`; no group is assumed to exist:
/// the shipped file comments the group alternative for a login without a
/// seat); shipped as `docs/user/examples/60-kiseki-rp2040.rules`.
pub const UDEV_RULE: &str = r#"SUBSYSTEM=="usb", ATTRS{idVendor}=="2e8a", ATTRS{idProduct}=="0003", MODE="0660", TAG+="uaccess""#;

/// Text for a boot device this user may not open.
pub fn permission_help(d: &BootDevice) -> String {
    format!(
        "the RP2040 boot device on USB {} ({}) cannot be opened by this user: no udev rule gives access to it. \
         Install the rule (once, as root):\n\n  {UDEV_RULE}\n\n\
         as /etc/udev/rules.d/60-kiseki-rp2040.rules (docs/user/examples/60-kiseki-rp2040.rules), run \
         `sudo udevadm control --reload-rules && sudo udevadm trigger`, and run this again. The rule covers the user logged in \
         at the machine (a desktop or console session); over ssh without a seat use a group instead (see the comments in \
         that file). Running the tool as root also works but is not recommended",
        d.usb_path,
        d.node.display()
    )
}

/// Timeout of each USB transfer. A sector erase is tens of milliseconds;
/// 3 s is generous (PROPOSED).
pub const TRANSFER_TIMEOUT: Duration = Duration::from_secs(3);

/// The claimed PICOBOOT interface of a real boot device.
pub struct NusbPicoboot {
    iface: nusb::Interface,
    out: nusb::Endpoint<nusb::transfer::Bulk, nusb::transfer::Out>,
    inp: nusb::Endpoint<nusb::transfer::Bulk, nusb::transfer::In>,
}

fn usb_error(e: nusb::transfer::TransferError) -> UsbError {
    use nusb::transfer::TransferError as T;
    match e {
        T::Stall => UsbError::Stall,
        T::Cancelled => UsbError::Timeout,
        T::Disconnected => UsbError::Gone,
        e => UsbError::Other(e.to_string()),
    }
}

/// What a USB device found at open time must equal for it to be the one
/// that was scanned: port path, ids, bus number, device address and (when
/// the scan read one) the serial. `Err` says what differs.
pub fn same_device(
    want: &BootDevice,
    path: &str,
    ids: (u16, u16),
    bus: u32,
    address: u32,
    serial: Option<&str>,
) -> Result<(), String> {
    let mut diff = Vec::new();
    if path != want.usb_path {
        diff.push(format!("port path {path}"));
    }
    if format!("{:04x}:{:04x}", ids.0, ids.1) != format!("{}:{}", ROM_USB_ID.0, ROM_USB_ID.1) {
        diff.push(format!("ids {:04x}:{:04x}", ids.0, ids.1));
    }
    if bus != want.bus || address != want.address {
        diff.push(format!("bus {bus} address {address}"));
    }
    if !want.serial.is_empty() && serial.is_some_and(|s| !s.eq_ignore_ascii_case(&want.serial)) {
        diff.push(format!("serial {}", serial.unwrap_or("")));
    }
    if diff.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the device that was scanned (USB {}, bus {} address {}, serial {}) is not the one found now ({})",
            want.usb_path,
            want.bus,
            want.address,
            if want.serial.is_empty() {
                "?"
            } else {
                &want.serial
            },
            diff.join(", ")
        ))
    }
}

/// The USB device that is `want`: the same port path (its sysfs name),
/// ids, bus, address and serial.
#[cfg(target_os = "linux")]
fn find_device(want: &BootDevice) -> Result<nusb::DeviceInfo, String> {
    use nusb::MaybeFuture;
    let usb_path = want.usb_path.as_str();
    let mut refused = None;
    nusb::list_devices()
        .wait()
        .map_err(|e| format!("cannot list USB devices: {e}"))?
        .find(|d| {
            if d.sysfs_path().file_name().and_then(|n| n.to_str()) != Some(usb_path) {
                return false;
            }
            match same_device(
                want,
                usb_path,
                (d.vendor_id(), d.product_id()),
                u32::from(d.busnum()),
                u32::from(d.device_address()),
                d.serial_number(),
            ) {
                Ok(()) => true,
                Err(e) => {
                    refused = Some(e);
                    false
                }
            }
        })
        .ok_or_else(|| {
            refused.unwrap_or_else(|| format!("no RP2040 boot device on USB {usb_path}"))
        })
}

/// Boot devices are found by their Linux sysfs path, which other systems
/// do not have.
#[cfg(not(target_os = "linux"))]
fn find_device(_want: &BootDevice) -> Result<nusb::DeviceInfo, String> {
    Err("RP2040 PICOBOOT flashing is only available on Linux".into())
}

/// Opens the boot device that was scanned (`want`) and claims its PICOBOOT
/// interface (vendor class 0xff, subclass 0, protocol 0, one bulk OUT and
/// one bulk IN endpoint). The device must be the same one: the same port
/// path, ids, bus, address and serial, else it is refused (it was
/// unplugged and another plugged in between the scan and now). `Err` says
/// why; a permission error says so.
pub fn open(want: &BootDevice) -> Result<NusbPicoboot, String> {
    use nusb::MaybeFuture;
    let usb_path = want.usb_path.as_str();
    let info = find_device(want)?;
    let dev = info.open().wait().map_err(|e| {
        if e.kind() == nusb::ErrorKind::PermissionDenied {
            format!("permission denied opening the boot device on USB {usb_path}")
        } else {
            format!("cannot open the boot device on USB {usb_path}: {e}")
        }
    })?;
    let cfg = dev
        .active_configuration()
        .map_err(|e| format!("boot device on USB {usb_path}: no active configuration ({e})"))?;
    let mut found = None;
    for i in cfg.interface_alt_settings() {
        if (i.class(), i.subclass(), i.protocol()) != (0xff, 0, 0) {
            continue;
        }
        let mut o = None;
        let mut n = None;
        for ep in i.endpoints() {
            if ep.transfer_type() != nusb::descriptors::TransferType::Bulk {
                continue;
            }
            match ep.direction() {
                nusb::transfer::Direction::Out => o = Some(ep.address()),
                nusb::transfer::Direction::In => n = Some(ep.address()),
            }
        }
        if let (Some(o), Some(n)) = (o, n) {
            found = Some((i.interface_number(), o, n));
            break;
        }
    }
    let Some((num, o, n)) = found else {
        return Err(format!(
            "the boot device on USB {usb_path} has no PICOBOOT interface (vendor class, two bulk endpoints)"
        ));
    };
    let iface = dev
        .claim_interface(num)
        .wait()
        .map_err(|e| format!("cannot claim the PICOBOOT interface on USB {usb_path}: {e}"))?;
    let out = iface
        .endpoint::<nusb::transfer::Bulk, nusb::transfer::Out>(o)
        .map_err(|e| format!("PICOBOOT OUT endpoint: {e}"))?;
    let inp = iface
        .endpoint::<nusb::transfer::Bulk, nusb::transfer::In>(n)
        .map_err(|e| format!("PICOBOOT IN endpoint: {e}"))?;
    Ok(NusbPicoboot { iface, out, inp })
}

impl PicobootUsb for NusbPicoboot {
    fn bulk_out(&mut self, data: &[u8]) -> Result<(), UsbError> {
        let c = self
            .out
            .transfer_blocking(nusb::transfer::Buffer::from(data), TRANSFER_TIMEOUT);
        c.status.map_err(usb_error)
    }

    fn bulk_in(&mut self, max: usize) -> Result<Vec<u8>, UsbError> {
        let mps = self.inp.max_packet_size().max(1);
        let len = max.max(1).div_ceil(mps) * mps;
        let c = self
            .inp
            .transfer_blocking(nusb::transfer::Buffer::new(len), TRANSFER_TIMEOUT);
        c.status.map_err(usb_error)?;
        Ok(c.buffer.into_vec())
    }

    fn control_out(&mut self, request_type: u8, request: u8) -> Result<(), UsbError> {
        use nusb::MaybeFuture;
        debug_assert_eq!(request_type, 0x41);
        let r = self
            .iface
            .control_out(
                nusb::transfer::ControlOut {
                    control_type: nusb::transfer::ControlType::Vendor,
                    recipient: nusb::transfer::Recipient::Interface,
                    request,
                    value: 0,
                    index: u16::from(self.iface.interface_number()),
                    data: &[],
                },
                TRANSFER_TIMEOUT,
            )
            .wait();
        // INTERFACE_RESET clears the halt on the device's side; the host's
        // data toggles are reset too.
        let _ = self.out.clear_halt().wait();
        let _ = self.inp.clear_halt().wait();
        r.map_err(usb_error)
    }

    fn control_in(
        &mut self,
        request_type: u8,
        request: u8,
        len: usize,
    ) -> Result<Vec<u8>, UsbError> {
        use nusb::MaybeFuture;
        debug_assert_eq!(request_type, 0xC1);
        self.iface
            .control_in(
                nusb::transfer::ControlIn {
                    control_type: nusb::transfer::ControlType::Vendor,
                    recipient: nusb::transfer::Recipient::Interface,
                    request,
                    value: 0,
                    index: u16::from(self.iface.interface_number()),
                    length: len as u16,
                },
                TRANSFER_TIMEOUT,
            )
            .wait()
            .map_err(usb_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// The shipped rules file carries the rule the message prints.
    #[test]
    fn a_changed_device_is_not_the_scanned_one() {
        let want = BootDevice {
            usb_path: "1-1.3".into(),
            serial: "E667".into(),
            node: "/dev/bus/usb/001/007".into(),
            bus: 1,
            address: 7,
            accessible: true,
        };
        let id = (0x2e8a, 0x0003);
        assert!(same_device(&want, "1-1.3", id, 1, 7, Some("e667")).is_ok());
        assert!(same_device(&want, "1-1.3", id, 1, 7, None).is_ok());
        // unplugged and replugged: a new address
        let e = same_device(&want, "1-1.3", id, 1, 9, Some("E667")).unwrap_err();
        assert!(e.contains("bus 1 address 9"), "{e}");
        // another board on the same port
        assert!(same_device(&want, "1-1.3", id, 1, 7, Some("E999")).is_err());
        assert!(same_device(&want, "1-1.3", (0x1d50, 0x614e), 1, 7, None).is_err());
        assert!(same_device(&want, "1-1.4", id, 1, 7, None).is_err());
    }

    #[test]
    fn shipped_udev_rule_matches() {
        let f = include_str!("../../../../docs/user/examples/60-kiseki-rp2040.rules");
        assert!(f.lines().any(|l| l == UDEV_RULE));
    }

    /// A fake sysfs and /dev: two boot devices (one accessible), a Kiseki
    /// device, an interface entry; nothing real is opened.
    #[test]
    fn boot_devices_from_a_fake_sysfs() {
        let root = std::env::temp_dir().join(format!("kiseki-rpboot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sys = root.join("sys");
        let dev = root.join("dev");
        let mk = |name: &str, vid: &str, pid: &str, bus: u32, num: u32, mode: u32| {
            let d = sys.join("bus/usb/devices").join(name);
            std::fs::create_dir_all(&d).unwrap();
            for (a, v) in [
                ("idVendor", vid.to_string()),
                ("idProduct", pid.to_string()),
                ("busnum", bus.to_string()),
                ("devnum", num.to_string()),
                ("serial", format!("E66{num}")),
            ] {
                std::fs::write(d.join(a), format!("{v}\n")).unwrap();
            }
            let n = dev.join(format!("bus/usb/{bus:03}/{num:03}"));
            std::fs::create_dir_all(n.parent().unwrap()).unwrap();
            std::fs::write(&n, b"").unwrap();
            std::fs::set_permissions(&n, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        mk("1-1.3", "2e8a", "0003", 1, 7, 0o600);
        mk("1-1.4", "2E8A", "0003", 1, 8, 0o000);
        mk("1-1.2", "1d50", "614e", 1, 5, 0o600);
        mk("1-1.3:1.0", "2e8a", "0003", 1, 9, 0o600);
        let v = boot_devices(&sys, &dev);
        let paths: Vec<&str> = v.iter().map(|d| d.usb_path.as_str()).collect();
        assert_eq!(paths, ["1-1.3", "1-1.4"]);
        assert!(v[0].accessible);
        assert_eq!(v[0].node, dev.join("bus/usb/001/007"));
        assert_eq!(v[0].serial, "E667");
        assert_eq!((v[0].bus, v[0].address), (1, 7));
        // root can access anything; the check is meaningful for others
        if !nix::unistd::Uid::effective().is_root() {
            assert!(!v[1].accessible);
        }
        let h = permission_help(&v[1]);
        assert!(h.contains(UDEV_RULE) && h.contains("1-1.4"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
