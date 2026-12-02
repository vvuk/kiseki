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

/// The USB physical path (`1-1.3`) of the device behind the character
/// device `node`, from `<sys>/dev/char/<major>:<minor>`: the name of the
/// first ancestor directory with an `idVendor` attribute. `None` for a
/// node that is not a USB device's (a pty).
pub fn usb_path(sys: &Path, node: &Path) -> Option<String> {
    let m = std::fs::metadata(node).ok()?;
    if !std::os::unix::fs::FileTypeExt::is_char_device(&m.file_type()) {
        return None;
    }
    let r = m.rdev();
    let major = ((r >> 8) & 0xfff) | ((r >> 32) & !0xfff);
    let minor = (r & 0xff) | ((r >> 12) & !0xff);
    usb_path_of_char(sys, major, minor)
}

/// [`usb_path`] from a device number.
pub fn usb_path_of_char(sys: &Path, major: u64, minor: u64) -> Option<String> {
    let dev = std::fs::canonicalize(sys.join("dev/char").join(format!("{major}:{minor}"))).ok()?;
    let sys = std::fs::canonicalize(sys).ok()?;
    dev.ancestors()
        .take_while(|d| d.starts_with(&sys) && *d != sys)
        .find(|d| d.join("idVendor").is_file())
        .and_then(|d| d.file_name())
        .map(|n| n.to_string_lossy().into_owned())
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
