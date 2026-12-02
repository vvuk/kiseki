// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Finding Kiseki USB devices without talking to them: the udev by-id
//! directory (id -> node) and the kernel's sysfs record of a node's USB
//! physical path (bus-port chain, `1-1.3`).

use kiseki_link::owner::usb_id_of;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// Every Kiseki USB device in the by-id directory `dir`: (device id, link
/// path), sorted by id. A missing directory is an empty list (no USB serial
/// device plugged in).
pub fn kiseki_devices(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut v: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let id = usb_id_of(&name)?.to_string();
            // A dangling link (the board just left) is not a device.
            std::fs::metadata(e.path()).ok()?;
            Some((id, e.path()))
        })
        .collect();
    v.sort();
    v
}

/// Katapult's default USB ids (`docs/katapult-interface.md` "USB
/// enumeration"; configurable at Katapult build time, the defaults are what
/// this tool recognises).
pub const KATAPULT_USB_ID: (&str, &str) = ("1d50", "6177");

/// The sysfs directory of the USB device behind the character device
/// `node` (from `<sys>/dev/char/<major>:<minor>`, the first ancestor with
/// an `idVendor` attribute). `None` for a node that is not a USB device's.
fn usb_dir(sys: &Path, node: &Path) -> Option<PathBuf> {
    let m = std::fs::metadata(node).ok()?;
    if !std::os::unix::fs::FileTypeExt::is_char_device(&m.file_type()) {
        return None;
    }
    let r = m.rdev();
    let major = ((r >> 8) & 0xfff) | ((r >> 32) & !0xfff);
    let minor = (r & 0xff) | ((r >> 12) & !0xff);
    usb_dir_of_char(sys, major, minor)
}

fn usb_dir_of_char(sys: &Path, major: u64, minor: u64) -> Option<PathBuf> {
    let dev = std::fs::canonicalize(sys.join("dev/char").join(format!("{major}:{minor}"))).ok()?;
    usb_ancestor(sys, &dev)
}

fn usb_ancestor(sys: &Path, dev: &Path) -> Option<PathBuf> {
    let sys = std::fs::canonicalize(sys).ok()?;
    dev.ancestors()
        .take_while(|d| d.starts_with(&sys) && *d != sys)
        .find(|d| d.join("idVendor").is_file())
        .map(Path::to_path_buf)
}

fn name_of(d: &Path) -> Option<String> {
    d.file_name().map(|n| n.to_string_lossy().into_owned())
}

fn attr(d: &Path, a: &str) -> String {
    std::fs::read_to_string(d.join(a))
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default()
}

/// The USB physical path (`1-1.3`) of the device behind the character
/// device `node`: the name of its USB device's sysfs directory. `None` for
/// a node that is not a USB device's (a pty).
pub fn usb_path(sys: &Path, node: &Path) -> Option<String> {
    usb_dir(sys, node).and_then(|d| name_of(&d))
}

/// [`usb_path`] from a device number.
pub fn usb_path_of_char(sys: &Path, major: u64, minor: u64) -> Option<String> {
    usb_dir_of_char(sys, major, minor).and_then(|d| name_of(&d))
}

/// Whether the USB device behind `node` has Katapult's USB ids.
pub fn is_katapult(sys: &Path, node: &Path) -> bool {
    usb_dir(sys, node).is_some_and(|d| {
        (
            attr(&d, "idVendor").as_str(),
            attr(&d, "idProduct").as_str(),
        ) == KATAPULT_USB_ID
    })
}

/// A serial device seen in sysfs: its node and its USB device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TtyDevice {
    /// The node (`<dev>/ttyACM0`).
    pub node: PathBuf,
    /// The USB physical path (`1-1.3`).
    pub usb_path: String,
    /// `vid:pid` (lower-case hex).
    pub usb_id: String,
}

impl TtyDevice {
    /// Whether it has Katapult's USB ids.
    pub fn is_katapult(&self) -> bool {
        self.usb_id == format!("{}:{}", KATAPULT_USB_ID.0, KATAPULT_USB_ID.1)
    }
}

/// Every USB serial device in `<sys>/class/tty` (the kernel's list, with
/// or without udev), with its node under `dev`. Sorted by node.
pub fn usb_ttys(sys: &Path, dev: &Path) -> Vec<TtyDevice> {
    let mut v: Vec<TtyDevice> = std::fs::read_dir(sys.join("class/tty"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let real = std::fs::canonicalize(e.path()).ok()?;
            let d = usb_ancestor(sys, &real)?;
            Some(TtyDevice {
                node: dev.join(&name),
                usb_path: name_of(&d)?,
                usb_id: format!("{}:{}", attr(&d, "idVendor"), attr(&d, "idProduct")),
            })
        })
        .collect();
    v.sort_by(|a, b| a.node.cmp(&b.node));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("kiseki-flash-usb-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn usb_path_from_a_fake_sysfs_tree() {
        let sys = tmp("sys");
        let dev = sys.join("devices/pci0/usb1/1-1/1-1.3");
        let tty = dev.join("1-1.3:1.0/tty/ttyACM0");
        std::fs::create_dir_all(&tty).unwrap();
        std::fs::write(dev.join("idVendor"), "1d50\n").unwrap();
        // the hub above has one too: the nearest wins
        std::fs::write(sys.join("devices/pci0/usb1/1-1/idVendor"), "1d6b\n").unwrap();
        std::fs::create_dir_all(sys.join("dev/char")).unwrap();
        std::os::unix::fs::symlink(
            "../../devices/pci0/usb1/1-1/1-1.3/1-1.3:1.0/tty/ttyACM0",
            sys.join("dev/char/166:0"),
        )
        .unwrap();
        assert_eq!(usb_path_of_char(&sys, 166, 0).as_deref(), Some("1-1.3"));
        assert_eq!(usb_path_of_char(&sys, 166, 1), None);
        // a pty (not a USB node) has none
        std::os::unix::fs::symlink("../../devices/virtual/tty/x", sys.join("dev/char/136:3"))
            .unwrap();
        std::fs::create_dir_all(sys.join("devices/virtual/tty/x")).unwrap();
        assert_eq!(usb_path_of_char(&sys, 136, 3), None);
        // the class/tty listing gives the node, path and ids
        std::fs::write(dev.join("idProduct"), "6177\n").unwrap();
        std::fs::create_dir_all(sys.join("class/tty")).unwrap();
        std::os::unix::fs::symlink(
            "../../devices/pci0/usb1/1-1/1-1.3/1-1.3:1.0/tty/ttyACM0",
            sys.join("class/tty/ttyACM0"),
        )
        .unwrap();
        std::os::unix::fs::symlink("../../devices/virtual/tty/x", sys.join("class/tty/x")).unwrap();
        let v = usb_ttys(&sys, Path::new("/dev"));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].node, PathBuf::from("/dev/ttyACM0"));
        assert_eq!(v[0].usb_path, "1-1.3");
        assert!(v[0].is_katapult());
    }

    #[test]
    fn by_id_listing_ignores_others_and_dangling_links() {
        let d = tmp("byid");
        let node = d.join("node");
        std::fs::write(&node, "").unwrap();
        std::os::unix::fs::symlink(&node, d.join("usb-Kiseki_Kiseki_device_skr-1-if00")).unwrap();
        std::os::unix::fs::symlink(&node, d.join("usb-Other_Thing_123-if00")).unwrap();
        std::os::unix::fs::symlink(d.join("gone"), d.join("usb-Kiseki_Kiseki_device_old-if00"))
            .unwrap();
        let v = kiseki_devices(&d);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].0, "skr-1");
        assert!(kiseki_devices(&d.join("missing")).is_empty());
    }
}
