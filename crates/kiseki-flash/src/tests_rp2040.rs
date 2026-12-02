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
use crate::env::{BoardState, Env, ExtCommand, Session};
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

const HASH: u64 = 0x1234_5678_9abc_def0;
const OLD: u64 = 0x77;
const BASE: u32 = 0x1000_0000;
const FLASH: usize = 2 * 1024 * 1024;

fn elf() -> Vec<u8> {
    let d: Vec<u8> = (0..9000u32).map(|i| (i * 31 % 253) as u8).collect();
    crate::image::tests::elf(&[(BASE, &d)])
}

fn ident(id: &str, hash: u64, schema: u64) -> Identity {
    Identity {
        protocol_version: PROTOCOL_VERSION,
        schema_hash: schema,
        build_hash: hash,
        device_id: DeviceId::new(id).unwrap(),
        firmware: FirmwareVersion::new("0.1.0").unwrap(),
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
    state: Result<BoardState, String>,
    schema: u64,
    /// The board's own USB path (`None`: unknown).
    usb: Option<String>,
    /// USB path the boot device appears on.
    boot_path: String,
    /// Another boot device (on this path).
    extra: Option<String>,
    accessible: bool,
    interactive: bool,
    answer: bool,
    /// `--uf2-dir` drive: (INFO_UF2.TXT, the mount's USB path).
    drive: Option<(String, Option<String>)>,
    entry: Result<BootloaderKind, String>,
}

impl RFake {
    fn new() -> Self {
        let clock = World::new(7);
        RFake {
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
            interactive: false,
            answer: true,
            drive: None,
            entry: Ok(BootloaderKind::RomUsb),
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
            return Some(OLD);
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
    entry: Result<BootloaderKind, String>,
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
    fn enter_bootloader(&mut self) -> Result<BootloaderKind, String> {
        let mut s = self.s.borrow_mut();
        s.log.push("enter".into());
        if matches!(self.entry, Ok(BootloaderKind::RomUsb) | Err(_)) {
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
        let schema = if h == OLD { self.schema } else { SCHEMA_HASH };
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
    fn ask(&mut self, p: &str) -> bool {
        self.s.borrow_mut().log.push(format!("ask {p}"));
        self.answer
    }
    fn say(&mut self, l: &str) {
        self.s.borrow_mut().log.push(format!("say {l}"));
    }
    fn interrupted(&self) -> bool {
        let s = self.s.borrow();
        s.interrupt_after.is_some_and(|k| s.rom.commands.len() >= k)
    }
    fn rp_boot_devices(&self) -> Vec<BootDevice> {
        let dev = |p: &str| BootDevice {
            usb_path: p.into(),
            serial: "E6614C".into(),
            node: format!("/dev/bus/usb/003/{}", p.len()).into(),
            accessible: self.accessible,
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
    fn open_picoboot(&mut self, usb_path: &str) -> Result<Box<dyn PicobootUsb>, String> {
        let mut s = self.s.borrow_mut();
        s.log.push(format!("open picoboot {usb_path}"));
        if !self.accessible {
            return Err("permission denied opening the boot device".into());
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
    fn write_uf2(&mut self, dir: &Path, uf2: &[u8]) -> Result<(), String> {
        let mut s = self.s.borrow_mut();
        s.log.push(format!("write uf2 {}", dir.display()));
        s.rom.write_uf2(uf2)?;
        s.phase = Phase::App;
        Ok(())
    }
    fn read_image(&self, _elf: &Path) -> Result<Vec<u8>, String> {
        Ok(elf())
    }
    fn hold_interrupts(&mut self, on: bool) {
        self.s.borrow_mut().log.push(format!("hold {on}"));
    }
}

fn target() -> Target {
    Target {
        device: Some("probe".into()),
        id: Some("eddy".into()),
        previous_id: None,
        config_path: None,
        link: LinkClass::Usb,
        board: "btt-eddy-usb".into(),
        chip: "RP2040".into(),
        rp2040: true,
        bootloader: "none".into(),
        elf: PathBuf::from("/fw/kiseki-fw-rp"),
        build_hash: HASH,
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
    assert!(ok.contains("came back as eddy"), "{ok}");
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
            .contains("no RP2040 boot device (2e8a:0003) appeared on USB 3-2"),
        "{e}"
    );
    assert!(e.message.contains("never used"), "{e}");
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
        e.message.contains("2 RP2040 boot devices on USB 3-2"),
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
    assert!(e.message.contains("--usb-path"), "{e}");
    assert!(!f.logged("enter"));
}

#[test]
fn energised_moving_and_other_schema_boards() {
    let mut f = RFake::new();
    f.state = Ok(BoardState {
        moving: vec![0],
        ..BoardState::default()
    });
    assert!(run(&mut f).unwrap_err().message.contains("moving"));
    assert!(!f.logged("enter"));

    let mut f = RFake::new();
    f.state = Ok(BoardState {
        heaters_on: vec![(0, 1000)],
        ..BoardState::default()
    });
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.contains("heater 0 is on"), "{e}");
    assert!(!f.logged("enter"));
    let ok = run_with(
        &mut f,
        Request {
            force_release: true,
            ..Request::default()
        },
    );
    assert!(ok.is_ok(), "{ok:?}");

    let mut f = RFake::new();
    f.schema = 0x42;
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
        e.message.contains("another schema") && e.message.contains("--usb-path 3-2"),
        "{e}"
    );
    assert!(!f.logged("enter"));
}

#[test]
fn the_entry_to_another_bootloader_is_refused() {
    let mut f = RFake::new();
    f.entry = Ok(BootloaderKind::Katapult);
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(f.rom().commands.is_empty());
    // a lost reply is not a failure by itself
    let mut f = RFake::new();
    f.entry = Err("timeout".into());
    assert!(run(&mut f).is_ok());
}

#[test]
fn permission_denied_prints_the_udev_rule() {
    let mut f = RFake::new();
    f.accessible = false;
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::InBootloader);
    assert!(e.message.contains(crate::picoboot::usb::UDEV_RULE), "{e}");
    assert!(e.message.contains("--usb-path 3-2"), "{e}");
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
        e.message.contains("PARTIAL image") && e.message.contains("2 of 3 sectors"),
        "{e}"
    );
    assert!(
        e.message.contains("hold its BOOT button") && e.message.contains("--usb-path 3-2"),
        "{e}"
    );
    let rom = f.rom();
    assert!(!rom.rebooted);
    assert_eq!(rom.erased.len(), 2);
    // and the same run again, naming the waiting board, finishes it
    f.s.borrow_mut().interrupt_after = None;
    let ok = run_with(&mut f, usb_path("3-2")).unwrap();
    assert!(ok.contains("came back as eddy"), "{ok}");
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
        assert!(e.message.contains(want), "{fault}: {e}");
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
        e.message.contains("did not come back") && e.message.contains("RP2040 ROM"),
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
    assert!(e.message.contains("--usb-path"), "{e}");
    assert!(f.rom().commands.is_empty());

    let e = run_with(&mut f, usb_path("9-9")).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.contains("no RP2040 boot device"), "{e}");

    let ok = run_with(&mut f, usb_path("3-2")).unwrap();
    assert!(ok.contains("came back as eddy"), "{ok}");
    assert!(f.logged("say probe: USB 3-2 is an RP2040 in its ROM bootloader"));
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
    let ok = run_with(&mut f, dir()).unwrap();
    assert!(ok.contains("came back as eddy"), "{ok}");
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
            .contains("not an RP2040 boot drive")
    );
    assert!(!f.logged("write uf2"));

    // the mount is on another port than --usb-path says
    let mut f = RFake::blank_in_bootsel();
    f.drive = Some((info.clone(), Some("3-3".into())));
    let mut r = dir();
    r.usb_path = Some("3-2".into());
    assert!(
        run_with(&mut f, r)
            .unwrap_err()
            .message
            .contains("not on USB 3-2")
    );
    assert!(!f.logged("write uf2"));

    // unverified: refused without a terminal, even with --yes
    let mut f = RFake::blank_in_bootsel();
    f.drive = Some((info.clone(), None));
    let mut r = dir();
    r.yes = true;
    let e = run_with(&mut f, r).unwrap_err();
    assert!(e.message.contains("UNVERIFIED"), "{e}");
    assert!(!f.logged("write uf2"));
    // on a terminal it is asked; a no writes nothing, a yes writes
    f.interactive = true;
    f.answer = false;
    assert!(run_with(&mut f, dir()).is_err());
    assert!(!f.logged("write uf2"));
    f.answer = true;
    assert!(run_with(&mut f, dir()).is_ok());
    assert!(f.logged("ask "));
}
