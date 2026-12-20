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

/// The USB port path of the device behind the block device `major:minor`
/// (`<sys>/dev/block/<major>:<minor>`, its first USB ancestor).
pub fn usb_path_of_block(sys: &Path, major: u64, minor: u64) -> Option<String> {
    let dev = std::fs::canonicalize(sys.join("dev/block").join(format!("{major}:{minor}"))).ok()?;
    usb_ancestor(sys, &dev).and_then(|d| name_of(&d))
}

/// The line of `INFO_UF2.TXT` that names the RP2040's boot drive. The
/// drive's volume name `RPI-RP2` is in the datasheet (section 2.8.4.1
/// p. 142); the file's exact contents are not: hardware test.
pub const RP2040_BOARD_ID: &str = "Board-ID: RPI-RP2";

/// Whether `info` (an `INFO_UF2.TXT`) names the RP2040 boot drive: some
/// line is `Board-ID:` and `RPI-RP2`, whatever its case, spacing or line
/// ending, and any other line (a bootloader version, a model) is ignored.
/// The file's real contents are UNVERIFIED (hardware test 235).
pub fn names_rp2040(info: &str) -> bool {
    info.lines().any(|l| {
        l.split_once(':').is_some_and(|(k, v)| {
            k.trim().eq_ignore_ascii_case("board-id") && v.trim().eq_ignore_ascii_case("rpi-rp2")
        })
    })
}

/// The RP2040 boot drive mounted at `dir`: its `INFO_UF2.TXT` and the USB
/// port path of the block device the mount is on (`None` if sysfs does
/// not show one).
pub fn uf2_drive(sys: &Path, dir: &Path) -> Result<(String, Option<String>), String> {
    let info = std::fs::read_to_string(dir.join("INFO_UF2.TXT")).map_err(|e| {
        format!(
            "{}: no readable INFO_UF2.TXT ({e}): not a mounted UF2 boot drive",
            dir.display()
        )
    })?;
    let m = std::fs::metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let r = std::os::unix::fs::MetadataExt::dev(&m);
    let major = ((r >> 8) & 0xfff) | ((r >> 32) & !0xfff);
    let minor = (r & 0xff) | ((r >> 12) & !0xff);
    Ok((info, usb_path_of_block(sys, major, minor)))
}

/// Why [`write_uf2`] failed, and how far it got.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Uf2WriteError {
    /// Every byte of the UF2 file had been handed to the kernel when this
    /// happened (only the sync, the close or the directory failed). The
    /// ROM reboots after the last block (datasheet 2.8.4.1 p. 142, 2.8.4.2
    /// p. 143) and the drive disappears: such an error is expected and
    /// proves nothing; the come-back check decides. `false`: the failure
    /// came before the last byte, so the flash may hold a partial image.
    pub all_written: bool,
    /// What the system said.
    pub message: String,
}

impl Uf2WriteError {
    fn before(m: String) -> Self {
        Uf2WriteError {
            all_written: false,
            message: m,
        }
    }
    fn after(m: String) -> Self {
        Uf2WriteError {
            all_written: true,
            message: m,
        }
    }
}

/// Writes `uf2` as `<dir>/kiseki.uf2` (a new file) and syncs it. The ROM
/// writes flash as the blocks arrive and reboots after the last one, so
/// the drive can vanish while the kernel is still flushing: an error after
/// the last byte went to the kernel is reported as such
/// ([`Uf2WriteError::all_written`]).
pub fn write_uf2(dir: &Path, uf2: &[u8]) -> Result<(), Uf2WriteError> {
    use std::io::Write as _;
    let f = dir.join("kiseki.uf2");
    let mut h = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&f)
        .map_err(|e| Uf2WriteError::before(format!("{}: {e}", f.display())))?;
    h.write_all(uf2)
        .map_err(|e| Uf2WriteError::before(format!("{}: {e}", f.display())))?;
    // From here every byte is with the kernel; the drive may be gone at
    // any moment.
    let synced = h
        .sync_all()
        .map_err(|e| Uf2WriteError::after(format!("{}: sync: {e}", f.display())));
    drop(h);
    let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
    synced
}

/// The kernel driver serving the serial node `node`: the first sysfs
/// directory with a `driver` link between the tty and its USB device
/// (`cdc_acm` for a board's own USB serial port, the USB interface's; a
/// USB-to-UART adapter's `ftdi_sio`, `ch341`, `cp210x`, `pl2303`, the
/// `ttyUSB*` port's). `None`: not a USB node, or no driver bound.
pub fn tty_driver(sys: &Path, node: &Path) -> Option<String> {
    let m = std::fs::metadata(node).ok()?;
    if !std::os::unix::fs::FileTypeExt::is_char_device(&m.file_type()) {
        return None;
    }
    let r = m.rdev();
    let major = ((r >> 8) & 0xfff) | ((r >> 32) & !0xfff);
    let minor = (r & 0xff) | ((r >> 12) & !0xff);
    tty_driver_of_char(sys, major, minor)
}

fn tty_driver_of_char(sys: &Path, major: u64, minor: u64) -> Option<String> {
    let tty = std::fs::canonicalize(sys.join("dev/char").join(format!("{major}:{minor}"))).ok()?;
    let usb = usb_ancestor(sys, &tty)?;
    tty.ancestors()
        .take_while(|d| *d != usb)
        .find_map(|d| std::fs::read_link(d.join("driver")).ok())
        .and_then(|l| name_of(&l))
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
    /// The USB device's serial number string (sysfs `serial`, as the
    /// device reports it), when it has one.
    pub serial: Option<String>,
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
                serial: std::fs::read_to_string(d.join("serial"))
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
            })
        })
        .collect();
    v.sort_by(|a, b| a.node.cmp(&b.node));
    v
}

/// The ROM loaders ([`crate::klipper::ROM_LOADERS`]) among the USB devices
/// in `<sys>/bus/usb/devices`: `<vid:pid> <name> on <USB path>`, sorted.
pub fn rom_loaders(sys: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(sys.join("bus/usb/devices"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let d = e.path();
            let id = format!("{}:{}", attr(&d, "idVendor"), attr(&d, "idProduct"));
            let (_, what) = crate::klipper::ROM_LOADERS.iter().find(|(i, _)| *i == id)?;
            Some(format!("{id} {what} on {}", name_of(&d)?))
        })
        .collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rom_loaders_are_found_by_their_ids() {
        let sys = tmp("roms");
        let devs = sys.join("bus/usb/devices");
        for (name, vid, pid) in [
            ("1-1.4", "0483", "df11"),
            ("1-1.2", "1d50", "614e"),
            ("3-1", "2e8a", "0003"),
        ] {
            std::fs::create_dir_all(devs.join(name)).unwrap();
            std::fs::write(devs.join(name).join("idVendor"), format!("{vid}\n")).unwrap();
            std::fs::write(devs.join(name).join("idProduct"), format!("{pid}\n")).unwrap();
        }
        assert_eq!(
            rom_loaders(&sys),
            vec![
                "0483:df11 STM32 ROM USB DFU on 1-1.4".to_string(),
                "2e8a:0003 RP2040 ROM USB boot on 3-1".to_string()
            ]
        );
        assert!(rom_loaders(&sys.join("none")).is_empty());
    }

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
        assert_eq!(v[0].serial, None);
        // the serial number string is kept as the device reports it
        std::fs::write(dev.join("serial"), "4B0012AbC\n").unwrap();
        let v = usb_ttys(&sys, Path::new("/dev"));
        assert_eq!(v[0].serial.as_deref(), Some("4B0012AbC"));
    }

    /// K-929: a board's own USB serial port is `cdc_acm` (on its USB
    /// interface); a USB-to-UART adapter's port has its own driver.
    #[test]
    fn tty_driver_tells_cdc_acm_from_a_uart_adapter() {
        let sys = tmp("drv");
        let drivers = sys.join("bus/usb/drivers");
        std::fs::create_dir_all(drivers.join("cdc_acm")).unwrap();
        std::fs::create_dir_all(sys.join("bus/usb-serial/drivers/ftdi_sio")).unwrap();
        std::fs::create_dir_all(sys.join("dev/char")).unwrap();
        // ttyACM0: .../1-1.3/1-1.3:1.0/tty/ttyACM0, the interface bound to cdc_acm.
        let acm = sys.join("devices/usb1/1-1.3");
        std::fs::create_dir_all(acm.join("1-1.3:1.0/tty/ttyACM0")).unwrap();
        std::fs::write(acm.join("idVendor"), "1d50\n").unwrap();
        std::os::unix::fs::symlink(drivers.join("cdc_acm"), acm.join("1-1.3:1.0/driver")).unwrap();
        std::os::unix::fs::symlink(
            "../../devices/usb1/1-1.3/1-1.3:1.0/tty/ttyACM0",
            sys.join("dev/char/166:0"),
        )
        .unwrap();
        assert_eq!(tty_driver_of_char(&sys, 166, 0).as_deref(), Some("cdc_acm"));
        // ttyUSB0: .../1-1.4/1-1.4:1.0/ttyUSB0/tty/ttyUSB0, the port bound
        // to ftdi_sio on the usb-serial bus (the interface too).
        let ftdi = sys.join("devices/usb1/1-1.4");
        std::fs::create_dir_all(ftdi.join("1-1.4:1.0/ttyUSB0/tty/ttyUSB0")).unwrap();
        std::fs::write(ftdi.join("idVendor"), "0403\n").unwrap();
        std::os::unix::fs::symlink(
            sys.join("bus/usb-serial/drivers/ftdi_sio"),
            ftdi.join("1-1.4:1.0/ttyUSB0/driver"),
        )
        .unwrap();
        std::fs::create_dir_all(drivers.join("ftdi_sio")).unwrap();
        std::os::unix::fs::symlink(drivers.join("ftdi_sio"), ftdi.join("1-1.4:1.0/driver"))
            .unwrap();
        std::os::unix::fs::symlink(
            "../../devices/usb1/1-1.4/1-1.4:1.0/ttyUSB0/tty/ttyUSB0",
            sys.join("dev/char/188:0"),
        )
        .unwrap();
        assert_eq!(
            tty_driver_of_char(&sys, 188, 0).as_deref(),
            Some("ftdi_sio")
        );
        // Nothing bound, or not a node: none.
        assert_eq!(tty_driver_of_char(&sys, 166, 1), None);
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
        // A CAN bridge image's tty is interface 1 (gs_usb is interface 0).
        std::os::unix::fs::symlink(&node, d.join("usb-Kiseki_Kiseki_device_manta-if01")).unwrap();
        std::os::unix::fs::symlink(&node, d.join("usb-Kiseki_Kiseki_device_manta-if02")).unwrap();
        let v = kiseki_devices(&d);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].0, "manta");
        assert_eq!(v[0].1, d.join("usb-Kiseki_Kiseki_device_manta-if01"));
        assert_eq!(v[1].0, "skr-1");
        assert!(kiseki_devices(&d.join("missing")).is_empty());
    }

    /// A mount's block device resolves to its USB device's port path; the
    /// UF2 file is written whole into the directory.
    #[test]
    fn block_device_path_and_uf2_write() {
        let d = tmp("block");
        let usbdev = d.join("devices/pci0/usb3/3-2");
        let disk = usbdev.join("3-2:1.0/host4/target4/4:0:0:0/block/sdb/sdb1");
        std::fs::create_dir_all(&disk).unwrap();
        std::fs::write(usbdev.join("idVendor"), "2e8a\n").unwrap();
        std::fs::create_dir_all(d.join("dev/block")).unwrap();
        std::os::unix::fs::symlink(&disk, d.join("dev/block/8:17")).unwrap();
        assert_eq!(usb_path_of_block(&d, 8, 17).as_deref(), Some("3-2"));
        assert_eq!(usb_path_of_block(&d, 8, 18), None);
        let mnt = tmp("mnt");
        assert!(uf2_drive(&d, &mnt).is_err(), "no INFO_UF2.TXT");
        std::fs::write(mnt.join("INFO_UF2.TXT"), "Board-ID: RPI-RP2\n").unwrap();
        let (info, _) = uf2_drive(&d, &mnt).unwrap();
        assert!(info.contains(RP2040_BOARD_ID));
        // tolerant of what is around the line, strict about the id
        assert!(names_rp2040(&info));
        assert!(names_rp2040(
            "UF2 Bootloader v3.0\r\nModel: Raspberry Pi RP2\r\nBoard-ID : rpi-rp2 \r\nextra: line\r\n"
        ));
        assert!(!names_rp2040("Board-ID: RPI-RP2350\n"));
        assert!(!names_rp2040("Model: Board-ID: RPI-RP2\n"));
        assert!(!names_rp2040(""));
        write_uf2(&mnt, &[7; 1024]).unwrap();
        // a directory that is not there: nothing was written
        let e = write_uf2(&mnt.join("gone"), &[7; 1024]).unwrap_err();
        assert!(!e.all_written, "{e:?}");
        assert_eq!(
            std::fs::read(mnt.join("kiseki.uf2")).unwrap(),
            vec![7; 1024]
        );
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&mnt);
    }
}
