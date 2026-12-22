// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `rp2040-rom` method's flow against a fake machine in virtual time: a
//! simulated Eddy USB that, on the bootloader request, "re-enumerates" as
//! the simulated ROM ([`SimRom`]) on the same fake USB port path, and after
//! REBOOT comes back as whatever image the flash then holds (the build hash
//! of this run only if every page of the image is in flash).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use crate::env::{BoardState, EnterError, Env, ExtCommand, Session};
use crate::picoboot::client::{PicobootUsb, UsbError};
use crate::picoboot::proto;
use crate::picoboot::sim::SimRom;
use crate::picoboot::usb::BootDevice;
use kiseki_proto::identity::Identity;
use kiseki_proto::{BootloaderKind, DeviceId, FirmwareVersion, PROTOCOL_VERSION, SCHEMA_HASH};
use kiseki_time::{Clock, World};
use kiseki_uf2::Page;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

const HASH: u64 = 0x01a4_1440_9abc_def0;
const OLD: u64 = 0x01a4_1440_0000_0077;
const BASE: u32 = 0x1000_0000;
const FLASH: usize = 2 * 1024 * 1024;

/// The image, with its build identity (a prebuilt run reads it; the other
/// runs ignore it).
fn elf() -> Vec<u8> {
    let d: Vec<u8> = (0..9000u32).map(|i| (i * 31 % 253) as u8).collect();
    crate::image::tests::firmware_elf(BASE, &d, HASH)
}

fn ident(id: &str, hash: u64, schema: u64) -> Identity {
    Identity {
        protocol_version: PROTOCOL_VERSION,
        schema_hash: schema,
        build_hash: hash,
        device_id: DeviceId::new(id).unwrap(),
        firmware: FirmwareVersion::new("0.1.0").unwrap(),
        image_id: kiseki_proto::ImageId::NONE,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    App,
    Boot,
}

struct Shared {
    phase: Phase,
    log: Vec<String>,
    rom: SimRom,
    /// The rom is lent out (an open PICOBOOT interface).
    lent: bool,
    /// Interrupt after this many PICOBOOT commands.
    interrupt_after: Option<usize>,
    /// The image's pages: what "the new image" is.
    pages: Vec<Page>,
}

type S = Rc<RefCell<Shared>>;

struct RFake {
    clock: Clock,
    s: S,
    /// Build hash the image on the board before the flash reports.
    old_hash: u64,
    state: Result<BoardState, String>,
    schema: u64,
    /// The board's own USB path (`None`: unknown).
    usb: Option<String>,
    /// USB path the boot device appears on.
    boot_path: String,
    /// Another boot device (on this path).
    extra: Option<String>,
    accessible: bool,
    /// The node becomes accessible at this scan (1-based; 0: never).
    ok_from_scan: usize,
    scans: std::cell::Cell<usize>,
    interactive: bool,
    answer: bool,
    /// `--uf2-dir` drive: (INFO_UF2.TXT, the mount's USB path).
    drive: Option<(String, Option<String>)>,
    /// The boot device's address on its bus, as scanned, and what it is
    /// when the flow opens it (another one: replugged in between).
    address: u32,
    address_at_open: u32,
    /// `--uf2-dir` write faults: the drive vanishes after the last byte
    /// (the sync fails), or it fails after this many blocks.
    uf2_vanish_after_write: bool,
    uf2_fail_mid_write: bool,
    entry: Result<BootloaderKind, EnterError>,
    /// What the image file holds after the first read, and the reads.
    elf_later: Option<Vec<u8>>,
    reads: std::cell::Cell<usize>,
    /// A signal counted before the run reached this flow (an earlier tool
    /// of a run of every device, K-776).
    interrupted_from_start: bool,
}

impl RFake {
    fn new() -> Self {
        let clock = World::new(7);
        RFake {
            old_hash: OLD,
            clock,
            s: Rc::new(RefCell::new(Shared {
                phase: Phase::App,
                log: Vec::new(),
                rom: SimRom::new(FLASH, &[0x11; 20_000]),
                lent: false,
                interrupt_after: None,
                pages: kiseki_uf2::rp2040_pages(&elf()).unwrap(),
            })),
            state: Ok(BoardState::default()),
            schema: SCHEMA_HASH,
            usb: Some("3-2".into()),
            boot_path: "3-2".into(),
            extra: None,
            accessible: true,
            ok_from_scan: 0,
            scans: std::cell::Cell::new(0),
            interactive: false,
            answer: true,
            drive: None,
            address: 5,
            address_at_open: 5,
            uf2_vanish_after_write: false,
            uf2_fail_mid_write: false,
            entry: Ok(BootloaderKind::RomUsb),
            elf_later: None,
            reads: std::cell::Cell::new(0),
            interrupted_from_start: false,
        }
    }
    fn blank_in_bootsel() -> Self {
        let f = Self::new();
        {
            let mut s = f.s.borrow_mut();
            s.phase = Phase::Boot;
            s.rom = SimRom::new(FLASH, &[]);
        }
        f
    }
    fn log(&self) -> Vec<String> {
        self.s.borrow().log.clone()
    }
    fn logged(&self, p: &str) -> bool {
        self.log().iter().any(|l| l.starts_with(p))
    }
    fn rom(&self) -> SimRom {
        self.s.borrow().rom.clone()
    }
    fn with_rom(&self, f: impl FnOnce(&mut SimRom)) {
        f(&mut self.s.borrow_mut().rom);
    }
    /// What runs after a reboot: the new image only if all its pages are in
    /// flash; the old one if the flash still holds it; else nothing.
    fn running(&self) -> Option<u64> {
        let s = self.s.borrow();
        if s.phase != Phase::App {
            return None;
        }
        if s.rom.erased.is_empty() && s.rom.commands.is_empty() && !s.rom.rebooted {
            return Some(self.old_hash);
        }
        s.pages
            .iter()
            .all(|(a, d)| s.rom.bytes(*a, 256) == d)
            .then_some(HASH)
    }
}

/// The ROM, lent to the flow; given back on drop.
struct FUsb {
    s: S,
}

impl FUsb {
    fn with<T>(&self, f: impl FnOnce(&mut SimRom) -> T) -> T {
        let mut s = self.s.borrow_mut();
        let n = s.rom.commands.len();
        if s.interrupt_after.is_some_and(|k| n >= k) {
            s.log.push("interrupt".into());
        }
        let r = f(&mut s.rom);
        if s.rom.rebooted {
            s.phase = Phase::App;
        }
        r
    }
}

impl PicobootUsb for FUsb {
    fn bulk_out(&mut self, d: &[u8]) -> Result<(), UsbError> {
        self.with(|r| r.bulk_out(d))
    }
    fn bulk_in(&mut self, m: usize) -> Result<Vec<u8>, UsbError> {
        self.with(|r| r.bulk_in(m))
    }
    fn control_out(&mut self, t: u8, q: u8) -> Result<(), UsbError> {
        self.with(|r| r.control_out(t, q))
    }
    fn control_in(&mut self, t: u8, q: u8, l: usize) -> Result<Vec<u8>, UsbError> {
        self.with(|r| r.control_in(t, q, l))
    }
}

impl Drop for FUsb {
    fn drop(&mut self) {
        let mut s = self.s.borrow_mut();
        s.lent = false;
        s.log.push("close picoboot".into());
    }
}

struct FSession {
    s: S,
    ident: Identity,
    state: Result<BoardState, String>,
    entry: Result<BootloaderKind, EnterError>,
}

impl Session for FSession {
    fn identify(&mut self) -> Result<Identity, String> {
        self.s.borrow_mut().log.push("identify".into());
        Ok(self.ident)
    }
    fn read_state(&mut self) -> Result<BoardState, String> {
        self.s.borrow_mut().log.push("state".into());
        self.state.clone()
    }
    fn enter_bootloader(&mut self) -> Result<BootloaderKind, EnterError> {
        let mut s = self.s.borrow_mut();
        s.log.push("enter".into());
        if matches!(
            self.entry,
            Ok(BootloaderKind::RomUsb) | Err(EnterError::NoReply(_))
        ) {
            s.phase = Phase::Boot;
        }
        self.entry.clone()
    }
}

impl Env for RFake {
    fn clock(&self) -> Clock {
        self.clock.clone()
    }
    fn usb_devices(&self) -> Vec<(String, PathBuf)> {
        match self.running() {
            Some(_) => vec![("eddy".into(), "/dev/ttyACM0".into())],
            None => vec![],
        }
    }
    fn usb_path(&self, path: &Path) -> Option<String> {
        (path == Path::new("/dev/ttyACM0"))
            .then(|| self.usb.clone())
            .flatten()
    }
    fn open(&mut self, path: &str) -> Result<Box<dyn Session>, String> {
        self.s.borrow_mut().log.push(format!("open {path}"));
        let Some(h) = self.running().filter(|_| path == "/dev/ttyACM0") else {
            return Err(format!("{path}: no such file"));
        };
        let schema = if h == self.old_hash {
            self.schema
        } else {
            SCHEMA_HASH
        };
        Ok(Box::new(FSession {
            s: self.s.clone(),
            ident: ident("eddy", h, schema),
            state: self.state.clone(),
            entry: self.entry.clone(),
        }))
    }
    fn run(&mut self, c: &ExtCommand, _t: Duration) -> Result<Option<i32>, String> {
        panic!("no tool runs in the rp2040-rom method: {}", c.render())
    }
    fn capture(&mut self, c: &ExtCommand, _t: Duration) -> Result<(Option<i32>, String), String> {
        panic!("no tool runs in the rp2040-rom method: {}", c.render())
    }
    fn interactive(&self) -> bool {
        self.interactive
    }

    fn interrupted(&self) -> bool {
        // No tool runs in this flow, so a signal is counted only from the
        // reboot request on (the wait for the boot device and the write).
        let s = self.s.borrow();
        self.interrupted_from_start
            || s.log.iter().any(|l| l == "enter")
                && s.interrupt_after.is_some_and(|k| s.rom.commands.len() >= k)
    }
    fn rp_boot_devices(&self) -> Vec<BootDevice> {
        let n = self.scans.get() + 1;
        self.scans.set(n);
        let acc = self.accessible || (self.ok_from_scan > 0 && n >= self.ok_from_scan);
        let dev = |p: &str| BootDevice {
            usb_path: p.into(),
            serial: "E6614C".into(),
            node: format!("/dev/bus/usb/003/{}", p.len()).into(),
            accessible: acc,
            bus: 3,
            address: self.address,
        };
        let mut v = Vec::new();
        if self.s.borrow().phase == Phase::Boot {
            v.push(dev(&self.boot_path));
        }
        if let Some(p) = &self.extra {
            v.push(dev(p));
        }
        v
    }
    fn open_picoboot(&mut self, dev: &BootDevice) -> Result<Box<dyn PicobootUsb>, String> {
        let usb_path = dev.usb_path.as_str();
        let mut s = self.s.borrow_mut();
        s.log.push(format!("open picoboot {usb_path}"));
        if !dev.accessible {
            return Err("permission denied opening the boot device".into());
        }
        if dev.address != self.address_at_open {
            return Err(format!(
                "the device that was scanned (USB {usb_path}, address {}) is not the one found now (address {})",
                dev.address, self.address_at_open
            ));
        }
        if s.phase != Phase::Boot || usb_path != self.boot_path || s.lent {
            return Err(format!("no RP2040 boot device on USB {usb_path}"));
        }
        s.lent = true;
        Ok(Box::new(FUsb { s: self.s.clone() }))
    }
    fn uf2_drive(&self, dir: &Path) -> Result<(String, Option<String>), String> {
        self.drive
            .clone()
            .ok_or_else(|| format!("{}: no readable INFO_UF2.TXT", dir.display()))
    }
    fn write_uf2(&mut self, dir: &Path, uf2: &[u8]) -> Result<(), crate::usb::Uf2WriteError> {
        let mut s = self.s.borrow_mut();
        s.log.push(format!("write uf2 {}", dir.display()));
        if self.uf2_fail_mid_write {
            // half the blocks reach the ROM, then the write fails
            let _ = s.rom.write_uf2_blocks(uf2, uf2.len() / 512 / 2);
            return Err(crate::usb::Uf2WriteError {
                all_written: false,
                message: "kiseki.uf2: Input/output error".into(),
            });
        }
        s.rom
            .write_uf2(uf2)
            .map_err(|m| crate::usb::Uf2WriteError {
                all_written: false,
                message: m,
            })?;
        s.phase = Phase::App;
        if self.uf2_vanish_after_write {
            return Err(crate::usb::Uf2WriteError {
                all_written: true,
                message: "kiseki.uf2: sync: No such device".into(),
            });
        }
        Ok(())
    }
    fn read_image(&self, _elf: &Path) -> Result<Vec<u8>, String> {
        let n = self.reads.replace(self.reads.get() + 1);
        Ok(match (&self.elf_later, n) {
            (Some(later), 1..) => later.clone(),
            _ => elf(),
        })
    }
    fn hold_interrupts(&mut self, on: bool) {
        self.s.borrow_mut().log.push(format!("hold {on}"));
    }
}
impl kiseki_term::Term for RFake {
    fn line(&mut self, l: &str) {
        self.s
            .borrow_mut()
            .log
            .push(format!("say {}", kiseki_term::plain(l)));
    }
    fn confirm(&mut self, p: &str) -> bool {
        self.s.borrow_mut().log.push(format!("ask {p}"));
        self.answer
    }
}

fn target() -> Target {
    Target {
        device: Some("probe".into()),
        id: Some("eddy".into()),
        previous_id: None,
        chip_suffix: false,
        config_path: None,
        link: LinkClass::Usb,
        board: "btt-eddy-usb".into(),
        chip: "RP2040".into(),
        rp2040: true,
        bootloader: "none".into(),
        elf: PathBuf::from("/fw/kiseki-fw-rp"),
        build_hash: HASH,
        can_interface: None,
        can_bitrate: None,
        uart_baud: None,
        katapult_baud: None,
        prebuilt: false,
        bridge: None,
        app_start: BASE,
        flash_end: BASE + FLASH as u32,
    }
}

fn run_with(f: &mut RFake, r: Request) -> Result<String, Failure> {
    kiseki_link::owner::private_lock_dir_for_tests();
    let p = plan(target(), r)?;
    assert_eq!(p.method, Method::Rp2040Rom);
    flash(&p, f)
}

fn run(f: &mut RFake) -> Result<String, Failure> {
    run_with(f, Request::default())
}

fn usb_path_yes(p: &str) -> Request {
    Request {
        yes: true,
        ..usb_path(p)
    }
}

fn usb_path(p: &str) -> Request {
    Request {
        usb_path: Some(p.into()),
        ..Request::default()
    }
}

#[test]
fn chosen_by_default_and_described() {
    let p = plan(target(), Request::default()).unwrap();
    assert_eq!(p.method, Method::Rp2040Rom);
    assert_eq!(p.timeouts.come_back, Duration::from_secs(15));
    let d = p.describe();
    for want in [
        "rp2040-rom",
        "2e8a:0003",
        "SAME USB port path",
        "FLASH_ERASE",
        "READ of every page",
        "60-kiseki-rp2040.rules",
    ] {
        assert!(d.contains(want), "{want}: {d}");
    }
    let d = plan(target(), usb_path("1-4")).unwrap().describe();
    assert!(
        d.contains("on USB 1-4") && !d.contains("kiseki/bootloader/enter"),
        "{d}"
    );
    for r in [
        Request {
            dead_board: true,
            ..Request::default()
        },
        Request {
            probe: Some("1:2".into()),
            ..Request::default()
        },
        Request {
            usb_path: Some("1".into()),
            port: Some("/dev/x".into()),
            ..Request::default()
        },
    ] {
        assert_eq!(plan(target(), r).unwrap_err().kind, ExitKind::Refused);
    }
    let mut t = target();
    t.rp2040 = false;
    t.bootloader = "katapult".into();
    assert!(
        plan(t, usb_path("1")).is_err(),
        "--usb-path is for rp2040-rom"
    );
}

#[test]
fn flashes_verifies_reboots_and_comes_back() {
    let mut f = RFake::new();
    let ok = run(&mut f).unwrap();
    assert!(ok.contains("ready as 'eddy'"), "{ok}");
    let rom = f.rom();
    assert!(rom.rebooted);
    // 9000 bytes: 36 pages in 3 sectors; only those erased
    assert_eq!(
        rom.erased.iter().copied().collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
    // the old image's tail past the last sector is kept
    assert!(
        rom.bytes(BASE + 12288, 20_000 - 12288)
            .iter()
            .all(|&b| b == 0x11)
    );
    let ids: Vec<u8> = rom.commands.iter().map(|c| c.0).collect();
    assert_eq!(
        &ids[..3],
        &[proto::EXCLUSIVE_ACCESS, proto::EXIT_XIP, proto::FLASH_ERASE]
    );
    assert_eq!(*ids.last().unwrap(), proto::REBOOT);
    let n = |k| ids.iter().filter(|&&c| c == k).count();
    assert_eq!(n(proto::FLASH_ERASE), 3);
    let log = f.log();
    let pos = |p: &str| log.iter().position(|l| l.starts_with(p)).unwrap();
    assert!(pos("identify") < pos("state"));
    assert!(pos("state") < pos("enter"));
    assert!(pos("enter") < pos("open picoboot 3-2"));
    assert!(pos("close picoboot") < log.len());
    assert!(log.contains(&"hold false".to_string()));
}

#[test]
fn a_boot_device_on_another_port_is_never_used() {
    let mut f = RFake::new();
    f.boot_path = "3-4".into();
    f.extra = Some("1-1".into());
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(
        e.message
            .to_string()
            .contains("no RP2040 boot device appeared on USB 3-2"),
        "{e}"
    );
    assert!(
        e.message.to_string().contains("RP2040 boot devices:"),
        "{e}"
    );
    assert!(!f.logged("open picoboot"));
    assert!(f.rom().commands.is_empty());
}

#[test]
fn two_boot_devices_on_the_path_are_refused() {
    let mut f = RFake::new();
    f.extra = Some("3-2".into());
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::InBootloader);
    assert!(
        e.message
            .to_string()
            .contains("2 RP2040 boot devices on USB 3-2"),
        "{e}"
    );
    assert!(!f.logged("open picoboot"));
}

#[test]
fn unknown_usb_path_is_refused_before_the_reboot() {
    let mut f = RFake::new();
    f.usb = None;
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.to_string().contains("--usb-path"), "{e}");
    assert!(!f.logged("enter"));
}

#[test]
fn energised_moving_and_other_schema_boards() {
    let mut f = RFake::new();
    f.state = Ok(BoardState {
        moving: vec![0],
        ..BoardState::default()
    });
    assert!(
        run(&mut f)
            .unwrap_err()
            .message
            .to_string()
            .contains("moving")
    );
    assert!(!f.logged("enter"));

    // Another schema (K-924): the state is unknown, so refused without a
    // terminal or --accept-unknown-state; accepted, the frozen request is
    // sent and the board flashed.
    let mut f = RFake::new();
    f.schema = 0x42;
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.to_string().contains("another schema"), "{e}");
    assert!(!f.logged("enter"));
    let mut f = RFake::new();
    f.schema = 0x42;
    let r = run_with(
        &mut f,
        Request {
            accept_unknown_state: true,
            ..Request::default()
        },
    );
    assert!(r.is_ok(), "{r:?}");
    assert!(f.logged("enter"));
    // An image too old to know the request: refused, naming --usb-path.
    let mut f = RFake::new();
    f.schema = 0x42;
    f.entry = Err(EnterError::NotUnderstood("UnknownKey".into()));
    let e = run_with(
        &mut f,
        Request {
            accept_unknown_state: true,
            ..Request::default()
        },
    )
    .unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message
            .to_string()
            .contains("does not know the bootloader request")
            && e.message.to_string().contains("--usb-path 3-2"),
        "{e}"
    );
}

#[test]
fn the_entry_to_another_bootloader_is_refused() {
    let mut f = RFake::new();
    f.entry = Ok(BootloaderKind::Katapult);
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    // The board was asked to reboot, so "nothing was touched" would be false.
    assert_eq!(e.nothing, Some("Nothing was written."), "{e:?}");
    assert!(f.rom().commands.is_empty());
    // a lost reply is not a failure by itself
    let mut f = RFake::new();
    f.entry = Err(EnterError::NoReply("timeout".into()));
    assert!(run(&mut f).is_ok());
}

#[test]
fn permission_denied_prints_the_udev_rule() {
    let mut f = RFake::new();
    f.accessible = false;
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::InBootloader);
    assert!(
        e.message
            .to_string()
            .contains(crate::picoboot::usb::UDEV_RULE),
        "{e}"
    );
    assert!(e.message.to_string().contains("--usb-path 3-2"), "{e}");
    assert!(f.rom().commands.is_empty());
}

#[test]
fn interrupt_stops_between_sectors_and_leaves_the_rom_waiting() {
    let mut f = RFake::new();
    // exclusive, exit-xip, erase + write of sector 0, erase + write of 1
    f.s.borrow_mut().interrupt_after = Some(6);
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::InBootloader);
    assert!(
        e.message.to_string().contains("PARTIAL image")
            && e.message.to_string().contains("2 of 3 sectors"),
        "{e}"
    );
    assert!(
        e.message.to_string().contains("hold BOOT")
            && e.message.to_string().contains("--usb-path 3-2"),
        "{e}"
    );
    let rom = f.rom();
    assert!(!rom.rebooted);
    assert_eq!(rom.erased.len(), 2);
    // and the same run again, naming the waiting board, finishes it
    f.s.borrow_mut().interrupt_after = None;
    let ok = run_with(&mut f, usb_path_yes("3-2")).unwrap();
    assert!(ok.contains("ready as 'eddy'"), "{ok}");
}

#[test]
fn faults_leave_the_rom_waiting_and_say_so() {
    for (k, fault) in ["stall", "vanish", "wrong", "before"].iter().enumerate() {
        let mut f = RFake::new();
        f.with_rom(|r| match *fault {
            "stall" => r.stall_on = Some((proto::WRITE, 1)),
            "vanish" => r.vanish_after = Some(5),
            "wrong" => r.wrong_read_at = Some(BASE + 0x1010),
            _ => r.stall_on = Some((proto::EXCLUSIVE_ACCESS, 0)),
        });
        let e = run(&mut f).unwrap_err();
        assert_eq!(e.kind, ExitKind::InBootloader, "{k}");
        let want = match *fault {
            "stall" | "vanish" => "PARTIAL image",
            "wrong" => "VERIFY FAILED",
            _ => "nothing was written",
        };
        assert!(e.message.to_string().contains(want), "{fault}: {e}");
        assert!(!f.rom().rebooted, "{fault}");
    }
}

#[test]
fn a_wrong_image_coming_back_fails() {
    let mut f = RFake::new();
    // the fake board boots the new image only if all pages are in flash:
    // a write that silently drops one page comes back as nothing
    f.s.borrow_mut().pages[5].1[0] ^= 1;
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(
        e.message.to_string().contains("did not come back")
            && e.message.to_string().contains("RP2040 ROM"),
        "{e}"
    );
}

/// The normal first flash of a blank Eddy USB: BOOT held at plug-in, named
/// by --usb-path; nothing Kiseki is sent before the write.
#[test]
fn a_blank_board_in_bootsel_is_written_when_named() {
    let mut f = RFake::blank_in_bootsel();
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused, "never found without being named");
    assert!(e.message.to_string().contains("--usb-path"), "{e}");
    assert!(f.rom().commands.is_empty());

    let e = run_with(&mut f, usb_path("9-9")).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message.to_string().contains("no RP2040 boot device"),
        "{e}"
    );

    let ok = run_with(&mut f, usb_path_yes("3-2")).unwrap();
    assert!(ok.contains("ready as 'eddy'"), "{ok}");
    assert!(f.logged("say Identity not checked: only the USB id 2e8a:0003 and the port path 3-2"));
    let log = f.log();
    assert!(
        log.iter().position(|l| l == "identify").unwrap()
            > log
                .iter()
                .position(|l| l.starts_with("open picoboot"))
                .unwrap()
    );
}

#[test]
fn uf2_dir_verified_unverified_and_wrong() {
    let info = "UF2 Bootloader v3.0\nModel: Raspberry Pi RP2\nBoard-ID: RPI-RP2\n".to_string();
    let dir = || Request {
        uf2_dir: Some("/media/RPI-RP2".into()),
        ..Request::default()
    };
    // verified by the mount's USB path
    let mut f = RFake::blank_in_bootsel();
    f.drive = Some((info.clone(), Some("3-2".into())));
    let ok = run_with(&mut f, Request { yes: true, ..dir() }).unwrap();
    assert!(ok.contains("ready as 'eddy'"), "{ok}");
    let pages = kiseki_uf2::rp2040_pages(&elf()).unwrap();
    assert!(pages.iter().all(|(a, d)| f.rom().bytes(*a, 256) == d));

    // not an RP2040 drive
    let mut f = RFake::blank_in_bootsel();
    f.drive = Some((
        "UF2 Bootloader\nBoard-ID: SAMD21\n".into(),
        Some("3-2".into()),
    ));
    assert!(
        run_with(&mut f, dir())
            .unwrap_err()
            .message
            .to_string()
            .contains("not an RP2040 boot drive")
    );
    assert!(!f.logged("write uf2"));

    // the mount is on another port than --usb-path says
    let mut f = RFake::blank_in_bootsel();
    f.drive = Some((info.clone(), Some("3-3".into())));
    let mut r = dir();
    r.yes = true;
    r.usb_path = Some("3-2".into());
    assert!(
        run_with(&mut f, r)
            .unwrap_err()
            .message
            .to_string()
            .contains("not on USB 3-2")
    );
    assert!(!f.logged("write uf2"));

    // unverified: the shared identity rule (user decision 2026-12-02).
    // No terminal, no --yes: refused, naming the flags.
    let mut f = RFake::blank_in_bootsel();
    f.drive = Some((info.clone(), None));
    let e = run_with(&mut f, dir()).unwrap_err();
    assert!(
        e.message.to_string().contains("could not be matched"),
        "{e}"
    );
    assert!(e.message.to_string().contains("--uf2-dir --yes"), "{e}");
    assert!(!f.logged("write uf2"));
    // --uf2-dir with --yes: written without a question, terminal or not,
    // after the notice.
    for interactive in [false, true] {
        let mut f = RFake::blank_in_bootsel();
        f.drive = Some((info.clone(), None));
        f.interactive = interactive;
        let mut r = dir();
        r.yes = true;
        assert!(run_with(&mut f, r).is_ok());
        assert!(f.logged("write uf2") && !f.logged("ask "));
        assert!(f.logged("say Identity not checked") && f.logged("say --yes with --uf2-dir"));
    }
    // on a terminal without --yes it is asked; a no writes nothing, a yes writes
    let mut f = RFake::blank_in_bootsel();
    f.drive = Some((info.clone(), None));
    f.interactive = true;
    f.answer = false;
    assert!(run_with(&mut f, dir()).is_err());
    assert!(!f.logged("write uf2"));
    f.answer = true;
    assert!(run_with(&mut f, dir()).is_ok());
    assert!(f.logged("ask "));
}

/// A board named by --usb-path or --uf2-dir has an identity that cannot be
/// checked: the shared rule (user decision 2026-12-02). The naming flag
/// with `--yes`: written without a question, terminal or not. A terminal
/// without `--yes`: asked. No terminal without `--yes`: refused before
/// anything is touched. The notice is printed in every case.
#[test]
fn a_named_board_is_asked_or_needs_yes_without_a_terminal() {
    let info = "Board-ID: RPI-RP2\n".to_string();
    let dir = |yes: bool| Request {
        uf2_dir: Some("/media/RPI-RP2".into()),
        yes,
        ..Request::default()
    };
    type Make = Box<dyn Fn(bool) -> Request>;
    let cases: Vec<(&str, Make)> = vec![
        (
            "--usb-path",
            Box::new(|yes| Request {
                yes,
                ..usb_path("3-2")
            }),
        ),
        ("--uf2-dir (port matched)", Box::new(dir)),
    ];
    for (what, req) in cases {
        for interactive in [false, true] {
            for yes in [false, true] {
                for answer in [true, false] {
                    if (!interactive || yes) && !answer {
                        continue;
                    }
                    let mut f = RFake::blank_in_bootsel();
                    f.drive = Some((info.clone(), Some("3-2".into())));
                    f.interactive = interactive;
                    f.answer = answer;
                    let r = run_with(&mut f, req(yes));
                    let case =
                        format!("{what} interactive {interactive} yes {yes} answer {answer}");
                    let wrote = f.logged("write uf2") || f.logged("open picoboot");
                    let asked = f.logged("ask ");
                    let notice = f.logged("say Identity not checked");
                    match (interactive, yes, answer) {
                        (_, true, _) => {
                            assert!(r.is_ok(), "{case}: {r:?}");
                            assert!(!asked && wrote, "{case}: no question with --yes");
                        }
                        (true, false, true) => {
                            assert!(r.is_ok(), "{case}: {r:?}");
                            assert!(asked && wrote, "{case}");
                        }
                        (true, false, false) => {
                            let e = r.unwrap_err();
                            assert!(
                                e.message.to_string().contains("not confirmed"),
                                "{case}: {e}"
                            );
                            assert!(asked && !wrote, "{case}");
                        }
                        (false, false, _) => {
                            let e = r.unwrap_err();
                            assert_eq!(e.kind, ExitKind::Refused, "{case}");
                            assert!(
                                e.message.to_string().contains("no terminal")
                                    && (e.message.to_string().contains("--usb-path --yes")
                                        || e.message.to_string().contains("--uf2-dir --yes")),
                                "{case}: {e}"
                            );
                            assert!(!asked && !wrote, "{case}: nothing touched");
                            assert!(
                                f.log().iter().all(|l| !l.starts_with("hold true")),
                                "{case}"
                            );
                        }
                    }
                    // the notice says what was and was not verified
                    assert!(notice, "{case}");
                    let n = f
                        .log()
                        .into_iter()
                        .find(|l| l.starts_with("say Identity not checked"))
                        .unwrap();
                    assert!(n.contains("only "), "{case}: {n}");
                    // The erase warning is its own note and still says ERASED.
                    assert!(
                        f.log()
                            .iter()
                            .any(|l| l.contains("Erasing and writing whichever RP2040")),
                        "{case}"
                    );
                }
            }
        }
    }
}

/// Finding 2: once every byte of the UF2 file is with the kernel, a failing
/// sync or a vanished drive is not a failed write: the come-back check
/// decides. Before the last byte it stays a failure.
#[test]
fn uf2_dir_a_vanished_drive_after_the_last_byte_is_not_a_failure() {
    let info = "Board-ID: RPI-RP2\n".to_string();
    let dir = Request {
        uf2_dir: Some("/media/RPI-RP2".into()),
        yes: true,
        ..Request::default()
    };
    // the drive disappears after the last write: the board comes back
    let mut f = RFake::blank_in_bootsel();
    f.drive = Some((info.clone(), Some("3-2".into())));
    f.uf2_vanish_after_write = true;
    let ok = run_with(&mut f, dir.clone()).unwrap();
    assert!(ok.contains("ready as 'eddy'"), "{ok}");
    assert!(f.logged("say Written whole, then: kiseki.uf2: sync: No such device"));

    // the same, but the board does not come back: the message says the
    // drive's disappearance is normal and gives the recovery
    let mut f = RFake::blank_in_bootsel();
    f.drive = Some((info.clone(), Some("3-2".into())));
    f.uf2_vanish_after_write = true;
    f.s.borrow_mut().pages[5].1[0] ^= 1; // the image the ROM wrote never boots
    let e = run_with(&mut f, dir.clone()).unwrap_err();
    assert!(
        e.message.to_string().contains("drive then disappeared")
            && e.message.to_string().contains("which is normal")
            && e.message.to_string().contains("did not come back")
            && e.message.to_string().contains("hold BOOT"),
        "{e}"
    );
    assert!(!e.message.to_string().contains("PARTIAL"), "{e}");

    // a failure before the last byte is a failure: PARTIAL, in bootloader
    let mut f = RFake::blank_in_bootsel();
    f.drive = Some((info, Some("3-2".into())));
    f.uf2_fail_mid_write = true;
    let e = run_with(&mut f, dir).unwrap_err();
    assert_eq!(e.kind, ExitKind::InBootloader);
    assert!(
        e.message.to_string().contains("PARTIAL")
            && e.message.to_string().contains("before its last byte"),
        "{e}"
    );
    assert!(!f.logged("say probe: every byte"));
    // and the come-back check never ran: no Identify of a new image
    assert!(!f.logged("identify"));
}

/// Finding 6: the device opened is the device that was scanned.
#[test]
fn a_boot_device_replugged_between_scan_and_open_is_refused() {
    let mut f = RFake::new();
    f.address_at_open = 9;
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::InBootloader);
    assert!(
        e.message.to_string().contains("is not the one found now"),
        "{e}"
    );
    assert!(f.rom().commands.is_empty());
}

/// Finding 5: after a transfer timeout the tool resets the PICOBOOT
/// interface (the datasheet's way to kill a stuck transfer) before giving
/// up, and the message says so.
#[test]
fn a_transfer_timeout_resets_the_interface_before_giving_up() {
    let mut f = RFake::new();
    f.with_rom(|r| r.timeout_on = Some((crate::picoboot::proto::FLASH_ERASE, 1)));
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::InBootloader);
    assert!(e.message.to_string().contains("INTERFACE_RESET"), "{e}");
    assert!(e.message.to_string().contains("PARTIAL"), "{e}");
    assert_eq!(f.rom().resets, 1);
    assert!(!f.rom().rebooted, "never rebooted after a failure");
}

/// `ks-fw flash --elf` for the Eddy USB: a matching prebuilt image
/// flashes as usual, the image of another build is refused before the
/// bootloader request.
#[test]
fn prebuilt_image_flashes_and_a_mismatch_is_refused_before_anything() {
    kiseki_link::owner::private_lock_dir_for_tests();
    let mut f = RFake::new();
    let p = plan(
        Target {
            prebuilt: true,
            bridge: None,
            ..target()
        },
        Request::default(),
    )
    .unwrap();
    let ok = flash(&p, &mut f).unwrap();
    assert!(ok.contains("ready as"), "{ok}");
    assert_eq!(f.running(), Some(HASH));

    let mut f = RFake::new();
    let p = plan(
        Target {
            prebuilt: true,
            bridge: None,
            build_hash: 0x4242,
            ..target()
        },
        Request::default(),
    )
    .unwrap();
    let e = flash(&p, &mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.to_string().contains("0x01a414409abcdef0"), "{e}");
    assert!(e.message.to_string().contains("0x0000000000004242"), "{e}");
    assert!(f.log().is_empty(), "{:?}", f.log());
    assert!(f.rom().commands.is_empty());
}

/// The image file replaced after the check: read once, the checked bytes
/// are the pages written (review of ksk-uxyw, finding 1).
#[test]
fn prebuilt_image_replaced_after_the_check_is_not_what_is_written() {
    kiseki_link::owner::private_lock_dir_for_tests();
    let mut f = RFake::new();
    let d: Vec<u8> = (0..9000u32).map(|i| (i * 7 % 251) as u8).collect();
    f.elf_later = Some(crate::image::tests::firmware_elf(BASE, &d, HASH));
    let p = plan(
        Target {
            prebuilt: true,
            bridge: None,
            ..target()
        },
        Request::default(),
    )
    .unwrap();
    let ok = flash(&p, &mut f).unwrap();
    assert!(ok.contains("ready as"), "{ok}");
    assert_eq!(f.reads.get(), 1);
    // Every page of the checked image is in flash.
    assert_eq!(f.running(), Some(HASH));
}

/// ksk-betq: the boot node is there before udev gives access; the scan is
/// repeated for a moment before the rule is blamed.
#[test]
fn a_boot_node_that_becomes_accessible_is_used() {
    let mut f = RFake::new();
    f.accessible = false;
    f.ok_from_scan = 6;
    let ok = run(&mut f).unwrap();
    assert!(ok.contains("ready as 'eddy'"), "{ok}");
}

/// An interrupt ends the wait for the boot node to become accessible.
#[test]
fn an_interrupt_ends_the_boot_node_rescan() {
    let mut f = RFake::new();
    f.accessible = false;
    f.s.borrow_mut().interrupt_after = Some(0);
    let e = run(&mut f).unwrap_err();
    assert!(
        e.message.to_string().contains("permission") || e.message.to_string().contains("udev"),
        "{e}"
    );
    assert!(f.scans.get() <= 3, "{} scans", f.scans.get());
}

/// The image against the running one on the `rp2040-rom` method (K-622,
/// review finding 9): an Eddy USB running an image for another board (same
/// CPU, so only the board-name hash differs) is refused after identify,
/// before the state reads and the reboot into the ROM.
#[test]
fn another_board_is_refused_before_the_reboot() {
    use kiseki_board::build_word::{LinkCode, Word, join};
    let word = |board: &str| {
        Word::new(
            "RP2040",
            2048,
            &kiseki_board::model::Bootloader::None,
            LinkCode::Usb,
            board,
        )
        .encode()
    };
    let mut f = RFake::new();
    f.old_hash = join(word("some-other-rp2040-board"), 1);
    let t = Target {
        build_hash: join(word("btt-eddy-usb"), 1),
        ..target()
    };
    kiseki_link::owner::private_lock_dir_for_tests();
    let p = plan(t, Request::default()).unwrap();
    assert_eq!(p.method, Method::Rp2040Rom);
    let e = flash(&p, &mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused, "{e}");
    assert!(
        e.message.to_string().contains("the board differ")
            && e.message.to_string().contains("--force-firmware-change"),
        "{e}"
    );
    assert!(f.logged("identify"), "{:?}", f.log());
    assert!(!f.logged("state") && !f.logged("enter"), "{:?}", f.log());
    assert!(f.rom().commands.is_empty());
}

/// K-735: the pre-check stops before the reboot request and asks nothing.
#[test]
fn precheck_stops_before_the_reboot_request() {
    kiseki_link::owner::private_lock_dir_for_tests();
    let mut f = RFake::new();
    let p = plan(target(), Request::default()).unwrap();
    let r = crate::precheck(&p, &mut f).unwrap();
    assert!(r.contains("checks passed, nothing written"), "{r}");
    assert!(f.logged("identify") && f.logged("state"), "{:?}", f.log());
    assert!(!f.logged("enter") && !f.rom().rebooted, "{:?}", f.log());
    // Named in its ROM bootloader: not pre-checked.
    let e = crate::precheck(&plan(target(), usb_path_yes("3-2")).unwrap(), &mut f).unwrap_err();
    assert!(e.message.to_string().contains("flashed alone"), "{e}");
    assert!(run(&mut f).unwrap().contains("ready as 'eddy'"));
}

/// K-776: a signal counted before this flow (an earlier tool of the run)
/// stops it before the reboot request: no reboot, no ROM command, nothing
/// asked, and no "Rebooting into" notice before the refusal.
#[test]
fn an_interrupt_before_the_confirmation_stops_before_the_reboot_request() {
    let mut f = RFake::new();
    f.interactive = true;
    f.interrupted_from_start = true;
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused, "{e}");
    assert!(e.message.to_string().starts_with("interrupted: "), "{e}");
    assert_eq!(e.nothing, Some("Nothing was touched."));
    assert!(
        !f.logged("enter")
            && !f.logged("ask")
            && !f.log().iter().any(|l| l.contains("Rebooting into")),
        "{:?}",
        f.log()
    );
    let rom = f.rom();
    assert!(!rom.rebooted && rom.commands.is_empty());
}

/// On a CAN link nothing is flashed, by whatever name: the message says how
/// to do it by hand.
#[test]
fn an_rp2040_on_can_is_refused() {
    for method in [None, Some(Method::Rp2040Rom)] {
        let mut t = target();
        t.link = LinkClass::Can;
        t.can_interface = Some("can0".into());
        let r = Request {
            method,
            ..Request::default()
        };
        let Err(e) = plan(t, r) else {
            panic!("planned a flash over CAN")
        };
        let e = format!("{e:?}");
        assert!(
            e.contains("probe: an RP2040 is not flashed over CAN") && e.contains("BOOT"),
            "{e}"
        );
    }
}
