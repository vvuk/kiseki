// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `katapult` method's flow against a fake machine in virtual time: a
//! fake board that, on the bootloader request, "re-enumerates" as a
//! simulated Katapult on a USB port path and after COMPLETE comes back as
//! the image written.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use crate::env::{BoardState, EnterError, Env, ExtCommand, Session};
use crate::katapult::client::{Port, SendError};
use crate::katapult::sim::{Fault, SimKatapult, SimPort};
use crate::usb::TtyDevice;
use kiseki_proto::identity::Identity;
use kiseki_proto::{BootloaderKind, DeviceId, FirmwareVersion, PROTOCOL_VERSION, SCHEMA_HASH};
use kiseki_time::{Clock, World};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

const HASH: u64 = 0x015c_0944_9abc_def0;
const OLD: u64 = 0x015c_0944_0000_0077;
const START: u32 = 0x0800_2000;

fn image() -> Vec<u8> {
    (0..3000u32).map(|i| (i * 13 % 251) as u8).collect()
}

fn ident(hash: u64, schema: u64) -> Identity {
    Identity {
        protocol_version: PROTOCOL_VERSION,
        schema_hash: schema,
        build_hash: hash,
        device_id: DeviceId::new("a").unwrap(),
        firmware: FirmwareVersion::new("0.1.0").unwrap(),
        image_id: kiseki_proto::ImageId::NONE,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    App,
    Boot,
    New,
}

struct Shared {
    phase: Phase,
    log: Vec<String>,
    port: Option<SimPort>,
    /// Interrupt after this many host frames to Katapult.
    interrupt_after: Option<u32>,
    interrupted: bool,
    /// The Katapult node has left the bus (sysfs shows nothing).
    kat_gone: bool,
}

type S = Rc<RefCell<Shared>>;

struct KFake {
    clock: Clock,
    s: S,
    /// Build hash the running application reports.
    app_hash: u64,
    state: Result<BoardState, String>,
    schema: u64,
    /// USB path of the Katapult that appears.
    kat_path: String,
    /// Another Katapult (on `extra_path`).
    extra: Option<String>,
    /// The board's own USB path (`None`: unknown).
    usb: Option<String>,
    /// Build hash the board comes back with.
    back_hash: u64,
    image_elf: Vec<u8>,
    /// What the image file holds after the first read (replaced after the
    /// check), and how often it was read.
    image_later: Option<Vec<u8>>,
    reads: std::cell::Cell<usize>,
    interactive: bool,
    /// The answer to every question.
    answer: bool,
    /// The new image appears on USB after COMPLETE.
    comes_back: bool,
    /// The id it appears under.
    back_id: String,
    /// The 1200-baud touch: `Ok(None)` clean; `Ok(Some(e))` a DTR request
    /// failed after the port was open; `Err` it could not be opened.
    touch: Result<Option<String>, String>,
    /// Whether the touch resets the board into Katapult.
    touch_resets: bool,
    /// The touch also writes this file (one that appears after the checks).
    touch_writes: Option<PathBuf>,
    /// The user interrupts the run right after the touch (Ctrl-C while
    /// the board does not come back).
    touch_interrupts: bool,
    /// The running image's answer to the bootloader request.
    entry: Result<BootloaderKind, EnterError>,
    /// open_katapult fails this many times with Permission denied first.
    kat_open_failures: usize,
    /// The text of those failures.
    kat_open_error: String,
    /// The first failure also takes the node off the bus.
    kat_open_vanishes: bool,
    /// The first failure also raises an interrupt.
    kat_open_interrupts: bool,
    /// The running board does not answer Identify (another firmware).
    silent: bool,
    /// Opening the running board's port fails with this.
    open_error: Option<String>,
    /// The kernel driver of the running board's port.
    driver: Option<String>,
    /// After COMPLETE a USB serial device that is not Katapult appears on
    /// the Katapult's USB path (another firmware starting again).
    other_back: bool,
    /// The running board's tty is listed in sysfs with this USB serial
    /// number (`None`: not listed).
    app_serial: Option<String>,
    /// The board on the running board's port, as Klipper sees it (a mute
    /// one by default: not Klipper).
    klipper: crate::klipper_sim::Shared,
    /// Everything sent on the Klipper port.
    klipper_sent: Rc<RefCell<Vec<u8>>>,
    /// After a touch that does not reach Katapult, the ROM loader shows on
    /// USB.
    rom_after_touch: bool,
    /// The USB path the ROM loader shows on (the board's: 1-1.3).
    rom_path: &'static str,
    /// The USB serial number of the device `other_back` shows.
    back_serial: Option<String>,
}

impl KFake {
    fn new() -> Self {
        let clock = World::new(5);
        let dev = SimKatapult::skr(&[0x11; 4096]);
        KFake {
            app_hash: OLD,
            clock: clock.clone(),
            s: Rc::new(RefCell::new(Shared {
                phase: Phase::App,
                log: Vec::new(),
                port: Some(SimPort::new(dev, clock)),
                interrupt_after: None,
                interrupted: false,
                kat_gone: false,
            })),
            state: Ok(BoardState::default()),
            schema: SCHEMA_HASH,
            kat_path: "1-1.3".into(),
            extra: None,
            usb: Some("1-1.3".into()),
            back_hash: HASH,
            image_elf: crate::image::tests::elf(&[(START, &image())]),
            image_later: None,
            reads: std::cell::Cell::new(0),
            interactive: false,
            answer: true,
            comes_back: true,
            back_id: "a".into(),
            touch: Ok(None),
            touch_resets: true,
            touch_writes: None,
            touch_interrupts: false,
            entry: Ok(BootloaderKind::Katapult),
            kat_open_failures: 0,
            kat_open_error: "Permission denied".into(),
            kat_open_vanishes: false,
            kat_open_interrupts: false,
            silent: false,
            open_error: None,
            driver: Some("cdc_acm".into()),
            other_back: false,
            app_serial: None,
            klipper: {
                let b = crate::klipper_sim::KlipperBoard::new(Vec::new(), 0);
                b.borrow_mut().mute = true;
                b
            },
            klipper_sent: Rc::default(),
            rom_after_touch: false,
            rom_path: "1-1.3",
            back_serial: None,
        }
    }
    fn log(&self) -> Vec<String> {
        self.s.borrow().log.clone()
    }
    fn logged(&self, p: &str) -> bool {
        self.log().iter().any(|l| l.starts_with(p))
    }
    fn said(&self, p: &str) -> bool {
        self.log().iter().any(|l| l.contains(p))
    }
    fn faults(&self, f: Vec<Fault>) {
        self.s.borrow_mut().port.as_mut().unwrap().faults = f;
    }
    fn dev(&self) -> SimKatapult {
        // The port is taken while open; it is put back on drop.
        self.s.borrow().port.as_ref().unwrap().dev.clone()
    }
}

struct FSession {
    s: S,
    ident: Identity,
    state: Result<BoardState, String>,
    entry: Result<BootloaderKind, EnterError>,
    silent: bool,
}

impl Session for FSession {
    fn identify(&mut self) -> Result<Identity, String> {
        self.s.borrow_mut().log.push("identify".into());
        if self.silent {
            return Err("no reply".into());
        }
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
            Ok(BootloaderKind::Katapult) | Err(EnterError::NoReply(_))
        ) {
            s.phase = Phase::Boot;
        }
        self.entry.clone()
    }
}

/// The open Katapult node: the shared simulated port, put back on drop.
struct FPort {
    s: S,
    port: Option<SimPort>,
}

impl Port for FPort {
    fn send(&mut self, b: &[u8], wait: Duration) -> Result<(), SendError> {
        let p = self.port.as_mut().unwrap();
        p.send(b, wait)?;
        let n = p.sends();
        let done = p.dev.completed;
        let mut s = self.s.borrow_mut();
        if s.interrupt_after.is_some_and(|k| n >= k) {
            s.interrupted = true;
        }
        if done {
            s.phase = Phase::New;
        }
        Ok(())
    }
    fn recv(&mut self, buf: &mut [u8], wait: Duration) -> Result<usize, String> {
        self.port.as_mut().unwrap().recv(buf, wait)
    }
}

impl Drop for FPort {
    fn drop(&mut self) {
        let mut s = self.s.borrow_mut();
        s.log.push("close katapult".into());
        s.port = self.port.take();
    }
}

impl Env for KFake {
    fn clock(&self) -> Clock {
        self.clock.clone()
    }
    fn usb_devices(&self) -> Vec<(String, PathBuf)> {
        match self.s.borrow().phase {
            Phase::App => vec![("a".into(), "/dev/ttyACM0".into())],
            Phase::Boot => vec![],
            Phase::New if self.comes_back => vec![(self.back_id.clone(), "/dev/ttyACM2".into())],
            Phase::New => vec![],
        }
    }
    fn usb_path(&self, path: &Path) -> Option<String> {
        match path.to_str() {
            Some("/dev/ttyACM0") => self.usb.clone(),
            Some("/dev/ttyACM1" | "/dev/ttyACM2") => Some(self.kat_path.clone()),
            _ => None,
        }
    }
    fn open(&mut self, path: &str) -> Result<Box<dyn Session>, String> {
        self.s.borrow_mut().log.push(format!("open {path}"));
        let ident = match (path, self.s.borrow().phase) {
            ("/dev/ttyACM0", Phase::App) if self.open_error.is_some() => {
                return Err(format!("{path}: {}", self.open_error.clone().unwrap()));
            }
            ("/dev/ttyACM0", Phase::App) => ident(self.app_hash, self.schema),
            ("/dev/ttyACM2", Phase::New) => Identity {
                device_id: DeviceId::new(&self.back_id).unwrap(),
                ..ident(self.back_hash, SCHEMA_HASH)
            },
            _ => return Err(format!("{path}: no such file")),
        };
        Ok(Box::new(FSession {
            s: self.s.clone(),
            ident,
            state: self.state.clone(),
            entry: self.entry.clone(),
            // The new image written answers.
            silent: self.silent && path == "/dev/ttyACM0",
        }))
    }
    fn run(&mut self, c: &ExtCommand, _t: Duration) -> Result<Option<i32>, String> {
        panic!("no tool runs in the katapult method: {}", c.render())
    }
    fn capture(&mut self, c: &ExtCommand, _t: Duration) -> Result<(Option<i32>, String), String> {
        panic!("no tool runs in the katapult method: {}", c.render())
    }
    fn interactive(&self) -> bool {
        self.interactive
    }

    fn interrupted(&self) -> bool {
        self.s.borrow().interrupted
    }
    fn is_katapult(&self, node: &Path) -> bool {
        node == Path::new("/dev/ttyACM1") && self.s.borrow().phase == Phase::Boot
    }
    fn usb_ttys(&self) -> Vec<TtyDevice> {
        let mut v = vec![];
        if self.s.borrow().phase == Phase::Boot && !self.s.borrow().kat_gone {
            v.push(TtyDevice {
                node: "/dev/ttyACM1".into(),
                usb_path: self.kat_path.clone(),
                usb_id: "1d50:6177".into(),
                serial: Some("KATAPULT0123".into()),
            });
        }
        if let (Some(serial), Phase::App) = (&self.app_serial, self.s.borrow().phase) {
            v.push(TtyDevice {
                node: "/dev/ttyACM0".into(),
                usb_path: self.usb.clone().unwrap_or_default(),
                usb_id: "1d50:614e".into(),
                serial: Some(serial.clone()),
            });
        }
        if self.other_back && self.s.borrow().phase == Phase::New {
            v.push(TtyDevice {
                node: "/dev/ttyACM2".into(),
                usb_path: self.kat_path.clone(),
                usb_id: "1d50:614e".into(),
                serial: self.back_serial.clone(),
            });
        }
        if let Some(p) = &self.extra {
            v.push(TtyDevice {
                node: "/dev/ttyACM9".into(),
                usb_path: p.clone(),
                usb_id: "1d50:6177".into(),
                serial: None,
            });
        }
        v
    }
    fn tty_driver(&self, node: &Path) -> Option<String> {
        (node == Path::new("/dev/ttyACM0"))
            .then(|| self.driver.clone())
            .flatten()
    }
    fn rom_loaders(&self) -> Vec<String> {
        if self.rom_after_touch && (self.logged("touch") || self.logged("enter")) {
            vec![format!("0483:df11 STM32 ROM USB DFU on {}", self.rom_path)]
        } else {
            Vec::new()
        }
    }
    fn open_klipper(&mut self, path: &str, baud: u32) -> Result<Box<dyn Port>, String> {
        self.s
            .borrow_mut()
            .log
            .push(format!("open klipper {path} {baud}"));
        if let Some(e) = &self.open_error {
            return Err(format!("{path}: {e}"));
        }
        Ok(Box::new(crate::klipper_sim::KlipperPort {
            board: self.klipper.clone(),
            clock: self.clock.clone(),
            sent: self.klipper_sent.clone(),
        }))
    }
    fn touch_1200(&mut self, path: &str) -> Result<Option<String>, String> {
        let mut s = self.s.borrow_mut();
        s.log.push(format!("touch {path}"));
        if let Some(w) = &self.touch_writes {
            std::fs::write(w, "theirs").unwrap();
        }
        s.interrupted |= self.touch_interrupts;
        if self.touch.is_ok() && self.touch_resets {
            s.phase = Phase::Boot;
        }
        self.touch.clone()
    }
    fn open_katapult(&mut self, node: &Path) -> Result<Box<dyn Port>, String> {
        let mut s = self.s.borrow_mut();
        s.log.push(format!("open katapult {}", node.display()));
        if self.kat_open_failures > 0 {
            self.kat_open_failures -= 1;
            s.kat_gone |= self.kat_open_vanishes;
            s.interrupted |= self.kat_open_interrupts;
            return Err(format!("{}: {}", node.display(), self.kat_open_error));
        }
        let port = s.port.take().ok_or("already open")?;
        Ok(Box::new(FPort {
            s: self.s.clone(),
            port: Some(port),
        }))
    }
    fn read_image(&self, _elf: &Path) -> Result<Vec<u8>, String> {
        let n = self.reads.replace(self.reads.get() + 1);
        Ok(match (&self.image_later, n) {
            (Some(later), 1..) => later.clone(),
            _ => self.image_elf.clone(),
        })
    }
    fn hold_interrupts(&mut self, on: bool) {
        self.s.borrow_mut().log.push(format!("hold {on}"));
    }
}
impl kiseki_term::Term for KFake {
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
        device: Some("mcu".into()),
        id: Some("a".into()),
        previous_id: None,
        chip_suffix: false,
        config_path: None,
        link: LinkClass::Usb,
        board: "btt-skr-mini-e3-v3.0".into(),
        chip: "STM32G0B1RE".into(),
        rp2040: false,
        bootloader: "katapult".into(),
        elf: PathBuf::from("/fw/kiseki-fw-stm32"),
        build_hash: HASH,
        can_interface: None,
        can_bitrate: None,
        uart_baud: None,
        katapult_baud: None,
        prebuilt: false,
        bridge: None,
        app_start: START,
        flash_end: 0x0808_0000,
    }
}

fn run_with(f: &mut KFake, r: Request) -> Result<String, Failure> {
    run_target(f, target(), r)
}

fn run_target(f: &mut KFake, t: Target, r: Request) -> Result<String, Failure> {
    kiseki_link::owner::private_lock_dir_for_tests();
    let mut p = plan(t, r)?;
    assert_eq!(p.method, Method::Katapult);
    p.timeouts.come_back = Duration::from_secs(2);
    p.timeouts.bootloader = Duration::from_secs(3);
    flash(&p, f)
}

fn run(f: &mut KFake) -> Result<String, Failure> {
    run_with(f, Request::default())
}

#[test]
fn flashes_verifies_and_comes_back() {
    let mut f = KFake::new();
    let ok = run(&mut f).unwrap();
    assert!(ok.contains("ready as 'a'"), "{ok}");
    let dev = f.dev();
    assert_eq!(dev.image(3000), image().as_slice());
    assert!(dev.completed);
    // every block written then read back: 47 blocks of 64; two blocks read
    // before the first write (the first and the last)
    let n = |k| dev.commands.iter().filter(|&&c| c == k).count();
    assert_eq!(n(0x12), 47);
    assert_eq!(n(0x14), 2 + 47);
    let cmds: Vec<u8> = dev.commands.clone();
    assert_eq!(&cmds[..4], &[0x11, 0x14, 0x14, 0x12], "{cmds:x?}");
    assert_eq!(n(0x13), 1);
    let log = f.log();
    let pos = |p: &str| log.iter().position(|l| l.starts_with(p)).unwrap();
    assert!(pos("identify") < pos("state"));
    assert!(pos("state") < pos("enter"));
    assert!(pos("enter") < pos("open katapult /dev/ttyACM1"));
    assert!(pos("close katapult") < pos("open /dev/ttyACM2"));
    assert!(log.contains(&"hold false".to_string()));
}

#[test]
fn a_bootloader_on_another_port_path_is_never_used() {
    let mut f = KFake::new();
    f.kat_path = "1-2".into();
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(e.message.to_string().contains("no Katapult device"), "{e}");
    assert!(
        e.message
            .to_string()
            .contains("/dev/ttyACM1 (USB 1-2, 1d50:6177)"),
        "{e}"
    );
    assert!(!f.logged("open katapult"));
    assert!(f.dev().commands.is_empty());
}

#[test]
fn a_stray_katapult_elsewhere_is_ignored() {
    let mut f = KFake::new();
    f.extra = Some("3-1".into());
    run(&mut f).unwrap();
    assert!(f.logged("open katapult /dev/ttyACM1"));
    assert!(!f.logged("open katapult /dev/ttyACM9"));
}

#[test]
fn two_katapults_on_the_path_are_refused() {
    let mut f = KFake::new();
    f.extra = Some("1-1.3".into());
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::InBootloader);
    assert!(e.message.to_string().contains("2 Katapult devices"), "{e}");
    assert!(!f.logged("open katapult"));
}

#[test]
fn unknown_usb_path_is_refused_before_the_reset() {
    let mut f = KFake::new();
    f.usb = None;
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.to_string().contains("USB port path"), "{e}");
    assert!(!f.logged("enter"));
}

#[test]
fn energised_and_moving_boards() {
    let mut f = KFake::new();
    f.state = Ok(BoardState {
        enabled: vec![2],
        ..Default::default()
    });
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(!f.logged("enter"));
    let mut f = KFake::new();
    f.state = Ok(BoardState {
        enabled: vec![2],
        ..Default::default()
    });
    run_with(
        &mut f,
        Request {
            force_release: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(f.logged("say mcu: motor 2 is enabled and holding (--force-release)"));

    // moving: refused whatever the flags
    let mut f = KFake::new();
    f.state = Ok(BoardState {
        moving: vec![0],
        ..Default::default()
    });
    let e = run_with(
        &mut f,
        Request {
            force_release: true,
            accept_unknown_state: true,
            yes: true,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(e.message.to_string().contains("moving"), "{e}");
    assert!(!f.logged("enter"));
    // only reads were sent
    assert!(f.log().iter().all(|l| l.starts_with("identify")
        || l.starts_with("state")
        || l.starts_with("open /dev/ttyACM0")
        || l.starts_with("say")));
}

/// K-924: an image on another schema gets the frozen bootloader request,
/// once its unknown state is accepted; no touch.
#[test]
fn another_schema_gets_the_frozen_request_and_needs_the_unknown_state_accepted() {
    let mut f = KFake::new();
    f.schema = 0x1;
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(!f.logged("touch") && !f.logged("enter"));
    let mut f = KFake::new();
    f.schema = 0x1;
    run_with(
        &mut f,
        Request {
            accept_unknown_state: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(f.logged("enter"));
    assert!(!f.logged("touch"));
}

/// K-924: an image too old to know the bootloader request (the error
/// reply) gets the 1200-baud touch instead; one that refuses (a motor
/// moving) is not touched.
#[test]
fn an_image_without_the_request_gets_the_touch_a_refusal_does_not() {
    let accept = Request {
        accept_unknown_state: true,
        ..Default::default()
    };
    let mut f = KFake::new();
    f.schema = 0x1;
    f.entry = Err(EnterError::NotUnderstood("UnknownKey".into()));
    run_with(&mut f, accept.clone()).unwrap();
    assert!(f.logged("enter") && f.logged("touch /dev/ttyACM0"));
    let mut f = KFake::new();
    f.schema = 0x1;
    f.entry = Err(EnterError::Refused(
        kiseki_proto::BootloaderError::MotorsMoving,
    ));
    let e = run_with(&mut f, accept).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.to_string().contains("MotorsMoving"), "{e}");
    assert!(!f.logged("touch"));
}

/// ksk-pkgs (seen on the SKR Mini E3 V3.0): the board resets on DTR
/// falling, so the DTR request fails (`Broken pipe`) although the touch
/// worked. The flash goes on; the wait for Katapult decides.
#[test]
fn a_touch_whose_dtr_request_fails_as_the_board_resets_still_flashes() {
    let mut f = KFake::new();
    f.schema = 0x1;
    f.entry = Err(EnterError::NotUnderstood("UnknownKey".into()));
    f.touch = Ok(Some("/dev/ttyACM0: Broken pipe".into()));
    run_with(
        &mut f,
        Request {
            accept_unknown_state: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(f.logged("open katapult"));
    assert!(
        f.log()
            .iter()
            .any(|l| l.contains("Broken pipe") && l.contains("may be resetting")),
        "{:?}",
        f.log()
    );
}

/// The same error with a board that did not reset: the wait for Katapult
/// times out and says so; no message claims that nothing was reset.
#[test]
fn a_touch_error_without_a_reset_fails_at_the_wait_for_katapult() {
    let mut f = KFake::new();
    f.schema = 0x1;
    f.entry = Err(EnterError::NotUnderstood("UnknownKey".into()));
    f.touch = Ok(Some("/dev/ttyACM0: Broken pipe".into()));
    f.touch_resets = false;
    let e = run_with(
        &mut f,
        Request {
            accept_unknown_state: true,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_ne!(e.kind, ExitKind::Refused, "{}", e.message);
    assert!(
        !e.message.to_string().contains("Nothing was reset"),
        "{}",
        e.message
    );
    assert!(!f.logged("open katapult"));
}

/// A port that cannot be opened at all: refused, nothing was sent.
#[test]
fn a_touch_that_cannot_open_the_port_is_refused() {
    let mut f = KFake::new();
    f.schema = 0x1;
    f.entry = Err(EnterError::NotUnderstood("UnknownKey".into()));
    f.touch = Err("/dev/ttyACM0: Permission denied".into());
    let e = run_with(
        &mut f,
        Request {
            accept_unknown_state: true,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message.to_string().contains("1200-baud touch failed"),
        "{}",
        e.message
    );
}

#[test]
fn connect_facts_mismatch_refuses_before_writing() {
    for tweak in [
        (|d: &mut SimKatapult| d.info.app_start = 0x0800_1000) as fn(&mut SimKatapult),
        |d| d.info.mcu = "stm32f446xx".into(),
        |d| d.info.block_size = 6,
    ] {
        let mut f = KFake::new();
        tweak(&mut f.s.borrow_mut().port.as_mut().unwrap().dev);
        let e = run(&mut f).unwrap_err();
        assert_eq!(e.kind, ExitKind::Failed);
        assert!(
            e.message.to_string().contains("refused before writing"),
            "{e}"
        );
        let dev = f.dev();
        assert!(!dev.commands.contains(&0x12), "a block was sent");
        assert!(dev.completed, "COMPLETE starts the old image");
        assert_eq!(dev.image(4096), &[0x11; 4096][..]);
    }
}

/// Delta review finding 1: a block size that does not divide the
/// application area pads the last block past the flash end; refused after
/// CONNECT, before the read-back check, with COMPLETE and nothing written.
#[test]
fn a_last_block_past_the_flash_end_is_refused_after_connect() {
    let mut f = KFake::new();
    f.image_elf = crate::image::tests::elf(&[(START, &[1; 64]), (0x0807_fff0, &[2; 16])]);
    f.s.borrow_mut().port.as_mut().unwrap().dev.info.block_size = 60;
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(
        e.message.to_string().contains("refused before writing"),
        "{e}"
    );
    assert!(e.message.to_string().contains("0x08080018"), "{e}");
    let dev = f.dev();
    assert!(!dev.commands.contains(&0x12), "a block was sent");
    assert!(!dev.commands.contains(&0x14), "a block was read");
    assert!(dev.completed, "COMPLETE starts the old image");
}

#[test]
fn image_below_the_app_offset_is_refused_before_anything() {
    let mut f = KFake::new();
    f.image_elf = crate::image::tests::elf(&[(0x0800_0000, &[1, 2, 3, 4])]);
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message.to_string().contains("overwrite the bootloader"),
        "{e}"
    );
    assert!(f.log().is_empty(), "{:?}", f.log());
}

#[test]
fn cut_off_mid_transfer_leaves_a_partial_image_and_says_so() {
    let mut f = KFake::new();
    f.faults(vec![Fault::CutOff(10)]);
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::InBootloader);
    assert!(e.message.to_string().contains("PARTIAL image"), "{e}");
    assert!(
        e.message
            .to_string()
            .contains("bootloader itself is intact"),
        "{e}"
    );
    assert!(e.message.to_string().contains("--port /dev/ttyACM1"), "{e}");
    assert!(!f.dev().completed);
    assert!(!f.logged("open /dev/ttyACM2"));
}

#[test]
fn transient_faults_are_recovered() {
    let mut f = KFake::new();
    f.faults(vec![
        Fault::DropReply(5),
        Fault::LongLength(12),
        Fault::CorruptSend(40),
        Fault::DelayReply(60, Duration::from_millis(900)),
    ]);
    run(&mut f).unwrap();
    assert_eq!(f.dev().image(3000), image().as_slice());
}

#[test]
fn verify_mismatch_is_a_loud_failure() {
    let mut f = KFake::new();
    f.s.borrow_mut().port.as_mut().unwrap().dev.wrong_read_back = Some(START + 64 * 20);
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::InBootloader);
    assert!(e.message.to_string().contains("VERIFY FAILED"), "{e}");
    assert!(!f.dev().completed);
}

#[test]
fn interrupt_stops_between_blocks() {
    let mut f = KFake::new();
    // CONNECT, two read-back checks, then blocks
    f.s.borrow_mut().interrupt_after = Some(12);
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::InBootloader);
    assert!(
        e.message
            .to_string()
            .starts_with("flash interrupted at block 10 of 47"),
        "{e}"
    );
    let dev = f.dev();
    assert!(!dev.completed);
    assert_eq!(dev.commands.iter().filter(|&&c| c == 0x12).count(), 9);
    assert!(f.log().last().unwrap() == "hold false" || f.logged("hold false"));
}

#[test]
fn already_in_katapult_by_port() {
    let mut f = KFake::new();
    f.s.borrow_mut().phase = Phase::Boot;
    let ok = run_with(
        &mut f,
        Request {
            port: Some("/dev/ttyACM1".into()),
            yes: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(ok.contains("ready as 'a'"));
    assert!(!f.logged("identify /dev/ttyACM1"));
    assert!(!f.logged("enter"));
    assert_eq!(f.dev().image(3000), image().as_slice());
}

/// The shared rule for an unchecked identity (user decision 2026-12-02)
/// on a board already in Katapult, named by --port: --port with --yes
/// writes without a question, terminal or not; a terminal without --yes
/// asks (yes writes, no touches nothing); no terminal without --yes
/// refuses naming the flags. The notice is printed in every case.
#[test]
fn already_in_katapult_identity_rule() {
    for interactive in [false, true] {
        for yes in [false, true] {
            for answer in [true, false] {
                if (!interactive || yes) && !answer {
                    continue;
                }
                let mut f = KFake::new();
                f.s.borrow_mut().phase = Phase::Boot;
                f.interactive = interactive;
                f.answer = answer;
                let r = run_with(
                    &mut f,
                    Request {
                        port: Some("/dev/ttyACM1".into()),
                        yes,
                        ..Default::default()
                    },
                );
                let case = format!("interactive {interactive} yes {yes} answer {answer}");
                let asked = f.logged("ask ");
                let written = f.dev().image(3000) == image().as_slice();
                assert!(
                    f.log()
                        .iter()
                        .any(|l| l.contains("Found bare Katapult bootloader")),
                    "{case}"
                );
                assert!(
                    f.log().iter().any(|l| l.contains("Writing image directly")),
                    "{case}"
                );
                // Owner's choice (K-733): no separate identity notice on
                // this path; the refusal and --yes line carry it.
                assert!(
                    !f.log().iter().any(|l| l.contains("Identity not checked")),
                    "{case}"
                );
                match (interactive, yes, answer) {
                    (_, true, _) => {
                        assert!(r.is_ok(), "{case}: {r:?}");
                        assert!(!asked && written, "{case}");
                    }
                    (true, false, true) => {
                        assert!(r.is_ok(), "{case}: {r:?}");
                        assert!(asked && written, "{case}");
                    }
                    (true, false, false) => {
                        let e = r.unwrap_err();
                        assert!(
                            e.message.to_string().contains("not confirmed"),
                            "{case}: {e}"
                        );
                        assert!(asked && !written, "{case}");
                    }
                    (false, false, _) => {
                        let e = r.unwrap_err();
                        assert_eq!(e.kind, ExitKind::Refused, "{case}");
                        assert!(
                            e.message.to_string().contains("no terminal")
                                && e.message.to_string().contains("--port /dev/ttyACM1 --yes"),
                            "{case}: {e}"
                        );
                        assert!(!asked && !written, "{case}");
                    }
                }
            }
        }
    }
}

/// A chip-suffixed image written to a board already in Katapult (no chip
/// id before the write): the notice says the suffix is checked only at the
/// come-back, and a board of the kind that comes back on this USB path
/// under another suffix fails naming it as the wrong board flashed
/// (ksk-mxnz review finding 3). The right board passes.
#[test]
fn already_in_katapult_chip_suffix_is_checked_at_the_come_back() {
    let suffixed = || Target {
        id: Some("tool-1c5d".into()),
        chip_suffix: true,
        ..target()
    };
    let req = || Request {
        port: Some("/dev/ttyACM1".into()),
        yes: true,
        ..Default::default()
    };
    let mut f = KFake::new();
    f.s.borrow_mut().phase = Phase::Boot;
    f.back_id = "tool-7572".into();
    let e = run_target(&mut f, suffixed(), req()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(
        e.message.to_string().starts_with("WRONG BOARD FLASHED")
            && e.message
                .to_string()
                .contains("came back as `tool-7572` (chip suffix 7572)")
            && e.message
                .to_string()
                .contains("not mcu `tool-1c5d` (chip suffix 1c5d)")
            && e.message.to_string().contains("mcu itself was not flashed"),
        "{e}"
    );
    assert!(
        f.log()
            .iter()
            .any(|l| l.contains("Chip suffix not checked") && l.contains("`tool-1c5d`")),
        "{:?}",
        f.log()
    );
    // A chip without a usable id comes back as `-none`: also named.
    let mut f = KFake::new();
    f.s.borrow_mut().phase = Phase::Boot;
    f.back_id = "tool-none".into();
    let e = run_target(&mut f, suffixed(), req()).unwrap_err();
    assert!(
        e.message
            .to_string()
            .contains("came back as `tool-none` (chip suffix none)"),
        "{e}"
    );
    // The right board.
    let mut f = KFake::new();
    f.s.borrow_mut().phase = Phase::Boot;
    f.back_id = "tool-1c5d".into();
    let ok = run_target(&mut f, suffixed(), req()).unwrap();
    assert!(ok.contains("ready as 'tool-1c5d'"), "{ok}");
    // The plan says where the suffix is and is not checked first.
    let p = plan(suffixed(), req()).unwrap();
    let text = p.describe();
    assert!(
        text.contains("A board already waiting in Katapult over USB (--port) shows no chip id")
            && text.contains("the UID read through the debug probe"),
        "{text}"
    );
}

#[test]
fn coming_back_with_another_hash_fails() {
    let mut f = KFake::new();
    f.back_hash = OLD;
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(e.message.to_string().contains("came back as `a`"), "{e}");
}

#[test]
fn interactive_asks_once() {
    let mut f = KFake::new();
    f.interactive = true;
    run(&mut f).unwrap();
    assert_eq!(f.log().iter().filter(|l| l.starts_with("ask")).count(), 1);
}

fn both_recoveries(m: &str) {
    assert!(m.contains("--port /dev/ttyACM1"), "{m}");
    assert!(m.contains("--flash-method probe-rs --dead-board"), "{m}");
    assert!(m.contains("does not depend"), "{m}");
}

/// A REQUEST_BLOCK reply laid out other than assumed is found by the
/// read-back check before the first write: COMPLETE, nothing written, the
/// assumption named, both recoveries (review finding 1).
#[test]
fn a_wrong_request_block_layout_refuses_before_any_write() {
    for (what, tweak) in [
        (
            "no address",
            Box::new(|d: &mut SimKatapult| d.layout.request_ack_addr = false)
                as Box<dyn Fn(&mut SimKatapult)>,
        ),
        (
            "extra bytes",
            Box::new(|d: &mut SimKatapult| d.layout.request_extra = 4),
        ),
    ] {
        let mut f = KFake::new();
        tweak(&mut f.s.borrow_mut().port.as_mut().unwrap().dev);
        let t0 = f.clock.now();
        let e = run(&mut f).unwrap_err();
        assert_eq!(e.kind, ExitKind::Failed, "{what}: {e}");
        assert!(
            e.message.to_string().contains("read-back check"),
            "{what}: {e}"
        );
        assert!(
            e.message.to_string().contains("nothing was written"),
            "{what}: {e}"
        );
        assert!(
            e.message.to_string().contains("open question 3"),
            "{what}: {e}"
        );
        assert!(
            e.message.to_string().contains("REQUEST_BLOCK"),
            "{what}: {e}"
        );
        assert!(
            e.message.to_string().contains("report this message"),
            "{what}: {e}"
        );
        both_recoveries(&e.message.to_string());
        let dev = f.dev();
        assert!(dev.block_addrs.is_empty(), "{what}: a block was sent");
        assert!(dev.erased.is_empty(), "{what}: a page was erased");
        assert_eq!(dev.image(4096), &[0x11; 4096][..], "{what}");
        assert!(dev.completed, "{what}: COMPLETE starts the old image");
        // recognised at the first reply, not after every attempt
        assert!(f.clock.now() - t0 < Duration::from_secs(1), "{what}");
    }
}

/// A SEND_BLOCK reply without the address is recognised at the first
/// block: the message says the first page is erased, the bootloader is
/// intact, COMPLETE was not sent, and gives both recoveries (finding 1).
#[test]
fn a_wrong_send_block_layout_is_diagnosed_at_the_first_block() {
    let mut f = KFake::new();
    f.s.borrow_mut()
        .port
        .as_mut()
        .unwrap()
        .dev
        .layout
        .send_ack_addr = false;
    let t0 = f.clock.now();
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::InBootloader, "{e}");
    assert!(e.message.to_string().contains("at the first block"), "{e}");
    assert!(
        e.message
            .to_string()
            .contains("first page at 0x08002000 was erased"),
        "{e}"
    );
    assert!(
        e.message.to_string().contains("NO runnable application"),
        "{e}"
    );
    assert!(
        e.message
            .to_string()
            .contains("bootloader itself is intact"),
        "{e}"
    );
    assert!(
        e.message.to_string().contains("COMPLETE was not sent"),
        "{e}"
    );
    assert!(e.message.to_string().contains("fails the same way"), "{e}");
    assert!(e.message.to_string().contains("SEND_BLOCK"), "{e}");
    both_recoveries(&e.message.to_string());
    let dev = f.dev();
    assert_eq!(dev.block_addrs, vec![START], "one block, not resent");
    assert!(!dev.completed);
    assert!(f.clock.now() - t0 < Duration::from_secs(1));
}

/// EOF acknowledged without a page count: accepted (finding 1).
#[test]
fn eof_without_a_page_count_is_accepted() {
    let mut f = KFake::new();
    f.s.borrow_mut().port.as_mut().unwrap().dev.layout.eof_count = false;
    run(&mut f).unwrap();
    assert!(f.dev().completed);
}

/// The read-back check reports what the first block holds (open question
/// 4's diagnostic): the old image's vector table here.
#[test]
fn the_first_block_is_described_before_the_write() {
    let mut f = KFake::new();
    let mut old = vec![0u8; 64];
    old[0..4].copy_from_slice(&0x2002_0000u32.to_le_bytes());
    old[4..8].copy_from_slice(&0x0800_2101u32.to_le_bytes());
    f.s.borrow_mut().port.as_mut().unwrap().dev.flash[..64].copy_from_slice(&old);
    run(&mut f).unwrap();
    assert!(
        f.log()
            .iter()
            .any(|l| l.contains("Existing contents: application firmware")),
        "{:?}",
        f.log()
    );
}

/// A bootloader whose read-back is a buffer passes the read-back after the
/// write (it proves nothing); the first block before the write shows it,
/// and the come-back check is what proves the write (finding 10).
#[test]
fn a_buffer_read_back_is_shown_by_the_first_block() {
    let mut f = KFake::new();
    f.s.borrow_mut().port.as_mut().unwrap().dev.read_buffer = true;
    run(&mut f).unwrap();
    assert!(
        f.log()
            .iter()
            .any(|l| l.contains("neither erased nor a vector table")),
        "{:?}",
        f.log()
    );
    // a wrong build hash coming back still fails: that is the proof
    let mut f = KFake::new();
    f.s.borrow_mut().port.as_mut().unwrap().dev.read_buffer = true;
    f.back_hash = 0x99;
    let e = run(&mut f).unwrap_err();
    assert!(e.message.to_string().contains("came back as `a`"), "{e}");
}

/// An interrupt after COMPLETE ends the come-back wait: written and
/// started, not checked (finding 6).
#[test]
fn an_interrupt_during_the_come_back_wait_ends_it() {
    let mut f = KFake::new();
    // never comes back: without the interrupt this waits 2 s
    f.comes_back = false;
    // CONNECT, 2 checks, 47 blocks, EOF, 47 read-backs, COMPLETE
    f.s.borrow_mut().interrupt_after = Some(1 + 2 + 47 + 1 + 47 + 1);
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(
        e.message
            .to_string()
            .starts_with("interrupted while waiting for mcu:"),
        "{e}"
    );
    assert!(f.dev().completed);
}

/// An image past the writable window (the chip's flash end, 0x0808_0000 on
/// the H723ZE behind its 128 KiB offset) is refused before anything is
/// touched (finding 13).
#[test]
fn an_image_past_the_window_is_refused_on_the_h723() {
    let mut f = KFake::new();
    f.image_elf = crate::image::tests::elf(&[(0x0802_0000, &vec![0x5A; 386 * 1024])]);
    kiseki_link::owner::private_lock_dir_for_tests();
    let mut t = target();
    t.chip = "STM32H723ZG".into();
    t.board = "btt-octopus-v1.1-h723".into();
    t.app_start = 0x0802_0000;
    t.flash_end = 0x0808_0000;
    let p = plan(t, Request::default()).unwrap();
    let e = flash(&p, &mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused, "{e}");
    assert!(
        e.message.to_string().contains("window ends at 0x08080000"),
        "{e}"
    );
    assert!(!f.logged("enter"), "{:?}", f.log());
}

/// An image above Katapult's default H723 `FLASH_SIZE` (256 KiB from the
/// flash start) but inside the chip's flash is accepted: Kiseki assumes a
/// Katapult built for the whole chip (user decision 2026-12-05).
#[test]
fn an_image_inside_the_chips_flash_is_accepted_on_the_h723() {
    let elf = crate::image::tests::elf(&[(0x0802_0000, &vec![0x5A; 130 * 1024])]);
    let mut t = target();
    t.chip = "STM32H723ZE".into();
    t.app_start = 0x0802_0000;
    t.flash_end = 0x0808_0000;
    let p = plan(t, Request::default()).unwrap();
    let img = crate::katflow::load_image(&p, &elf).unwrap();
    assert_eq!(img.len(), 130 * 1024);
}

/// `ks-fw flash --elf`: a prebuilt image is flashed exactly as a
/// fresh one once its build identity matches.
fn run_prebuilt(f: &mut KFake) -> Result<String, Failure> {
    kiseki_link::owner::private_lock_dir_for_tests();
    let mut p = plan(
        Target {
            prebuilt: true,
            bridge: None,
            ..target()
        },
        Request::default(),
    )?;
    p.timeouts.come_back = Duration::from_secs(2);
    p.timeouts.bootloader = Duration::from_secs(3);
    flash(&p, f)
}

#[test]
fn prebuilt_image_flashes_and_comes_back() {
    let mut f = KFake::new();
    f.image_elf = crate::image::tests::firmware_elf(START, &image(), HASH);
    let ok = run_prebuilt(&mut f).unwrap();
    assert!(ok.contains("ready as 'a'"), "{ok}");
    let mut want = image();
    want[16..24].copy_from_slice(&HASH.to_le_bytes());
    assert_eq!(f.dev().image(3000), want.as_slice());
    assert!(f.dev().completed);
}

#[test]
fn prebuilt_image_of_another_build_is_refused_before_anything() {
    let mut f = KFake::new();
    f.image_elf = crate::image::tests::firmware_elf(START, &image(), 0xdead_beef);
    let e = run_prebuilt(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.to_string().contains("0x00000000deadbeef"), "{e}");
    assert!(e.message.to_string().contains("0x015c09449abcdef0"), "{e}");
    assert!(e.message.to_string().contains("device `mcu`"), "{e}");
    assert!(f.log().is_empty(), "{:?}", f.log());
    assert!(f.dev().commands.is_empty());
}

#[test]
fn prebuilt_image_without_identity_is_refused_before_anything() {
    let mut f = KFake::new();
    // An image from before the identity static: no symbol table.
    let e = run_prebuilt(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message.to_string().contains("carries no build identity"),
        "{e}"
    );
    assert!(e.message.to_string().contains("rebuild it"), "{e}");
    assert!(f.log().is_empty(), "{:?}", f.log());
    // The right hash at the wrong address (another bootloader offset).
    let mut f = KFake::new();
    f.image_elf = crate::image::tests::firmware_elf(0x0800_0000, &image(), HASH);
    let e = run_prebuilt(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message.to_string().contains("overwrite the bootloader"),
        "{e}"
    );
    assert!(f.log().is_empty(), "{:?}", f.log());
}

/// The image file replaced after the check (another image of the same hash,
/// other bytes): it is read once, and the checked bytes are the ones written
/// (review of ksk-uxyw, finding 1).
#[test]
fn prebuilt_image_replaced_after_the_check_is_not_what_is_written() {
    let mut f = KFake::new();
    f.image_elf = crate::image::tests::firmware_elf(START, &image(), HASH);
    let other: Vec<u8> = image().iter().map(|b| b ^ 0x5a).collect();
    f.image_later = Some(crate::image::tests::firmware_elf(START, &other, HASH));
    let ok = run_prebuilt(&mut f).unwrap();
    assert!(ok.contains("ready as 'a'"), "{ok}");
    assert_eq!(f.reads.get(), 1);
    let mut want = image();
    want[16..24].copy_from_slice(&HASH.to_le_bytes());
    assert_eq!(f.dev().image(3000), want.as_slice());
}

/// A prebuilt ELF with two segments over the same flash bytes (the second
/// with another hash where the static loads): refused before anything, as
/// the bytes written would depend on which one wins (review of ksk-uxyw,
/// finding 5).
#[test]
fn prebuilt_image_with_overlapping_segments_is_refused_before_anything() {
    let mut f = KFake::new();
    let mut b = image();
    b[16..24].copy_from_slice(&HASH.to_le_bytes());
    f.image_elf = crate::image::tests::elf_with_symbol(
        &[(START, &b), (START + 16, &0xbadu64.to_le_bytes())],
        "IMAGE_BUILD_HASH",
        START + 16,
    );
    let e = run_prebuilt(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(f.log().is_empty(), "{:?}", f.log());
    assert!(f.dev().commands.is_empty());
}

/// A prebuilt ELF with a segment loaded at 0xFFFF_0000 (an image linked for
/// another layout): refused before anything as not fitting, without
/// flattening the 4 GB span (review of ksk-uxyw, delta finding 1).
#[test]
fn prebuilt_image_with_a_far_segment_is_refused_without_a_large_allocation() {
    let mut f = KFake::new();
    let mut b = image();
    b[16..24].copy_from_slice(&HASH.to_le_bytes());
    f.image_elf = crate::image::tests::elf_with_symbol(
        &[(START, &b), (0xFFFF_0000, &[1u8; 16])],
        "IMAGE_BUILD_HASH",
        START + 16,
    );
    let e = run_prebuilt(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message.to_string().contains("past the end of flash"),
        "{e}"
    );
    assert!(f.log().is_empty(), "{:?}", f.log());
}

/// hwtest 271 through the whole flow: Katapult stalls 4 s on the first
/// SEND_BLOCK of each erase unit (here every 2 KiB page holding the old
/// image, standing in for the H723's 128 KiB sectors); the flash succeeds.
#[test]
fn erase_stalls_are_waited_out_by_the_flow() {
    for blocking in [false, true] {
        let mut f = KFake::new();
        {
            let mut s = f.s.borrow_mut();
            let p = s.port.as_mut().unwrap();
            p.dev.erase_stall = Some((2048, Duration::from_secs(4)));
            p.blocking_writes = blocking;
        }
        run(&mut f).unwrap_or_else(|e| panic!("blocking {blocking}: {e}"));
        let dev = f.dev();
        assert_eq!(dev.image(3000), image().as_slice());
        assert!(dev.stalls >= 1, "blocking {blocking}");
        assert_eq!(dev.reerased, 0, "blocking {blocking}");
    }
}

/// A Katapult silent past the bound mid-flash: the message names the
/// block, its address, the time waited, that the board waits in Katapult,
/// and the command to run again.
#[test]
fn a_stall_past_the_bound_says_where_and_how_to_retry() {
    let mut f = KFake::new();
    f.s.borrow_mut().port.as_mut().unwrap().dev.erase_stall = Some((2048, Duration::from_secs(30)));
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::InBootloader);
    let m = e.message.to_string();
    assert!(
        m.starts_with("flash failed at block 1 of 47, address 0x08002000 (no reply from Katapult to SEND_BLOCK for 10.0 s"),
        "{m}"
    );
    assert!(
        m.contains("PARTIAL image")
            && m.contains("waits in Katapult")
            && m.contains("bootloader itself is intact"),
        "{m}"
    );
    assert!(
        m.contains("run again with --port /dev/ttyACM1 --yes"),
        "{m}"
    );
    assert!(!f.dev().completed);
}

/// ksk-betq: the node exists before udev gives its group; the open is
/// retried (virtual time) and the flash goes through.
#[test]
fn katapult_open_retries_permission_denied_after_enumeration() {
    let mut f = KFake::new();
    f.kat_open_failures = 5;
    let t0 = f.clock.now();
    let ok = run(&mut f).unwrap();
    assert!(ok.contains("ready as 'a'"), "{ok}");
    assert_eq!(
        f.log()
            .iter()
            .filter(|l| l.starts_with("open katapult"))
            .count(),
        6
    );
    assert!(f.clock.now() - t0 >= Duration::from_millis(500));
}

#[test]
fn katapult_open_retries_for_a_named_port_too() {
    let mut f = KFake::new();
    f.s.borrow_mut().phase = Phase::Boot;
    f.kat_open_failures = 2;
    let ok = run_with(
        &mut f,
        Request {
            port: Some("/dev/ttyACM1".into()),
            yes: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(ok.contains("ready as 'a'"));
}

/// Past the bound the error is accurate: still in Katapult, how to recover.
#[test]
fn katapult_open_gives_up_after_the_bound_with_an_accurate_message() {
    let mut f = KFake::new();
    f.kat_open_failures = usize::MAX;
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::InBootloader);
    assert!(e.message.to_string().contains("Permission denied"), "{e}");
    assert!(e.message.to_string().contains("waits in Katapult"), "{e}");
    assert!(e.message.to_string().contains("dialout"), "{e}");
    assert!(
        e.message.to_string().contains("--port /dev/ttyACM1 --yes"),
        "{e}"
    );
    let n = f
        .log()
        .iter()
        .filter(|l| l.starts_with("open katapult"))
        .count();
    assert!((25..=40).contains(&n), "{n} tries");

    let mut f = KFake::new();
    f.s.borrow_mut().phase = Phase::Boot;
    f.kat_open_failures = usize::MAX;
    let e = run_with(
        &mut f,
        Request {
            port: Some("/dev/ttyACM1".into()),
            yes: true,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(e.message.to_string().contains("still in Katapult"), "{e}");
    assert!(e.message.to_string().contains("dialout"), "{e}");
}

fn open_count(f: &KFake) -> usize {
    f.log()
        .iter()
        .filter(|l| l.starts_with("open katapult"))
        .count()
}

/// A node that enumerated and then left its USB path is not waited for
/// (its name could soon be another board's).
#[test]
fn a_vanished_katapult_node_is_not_retried() {
    let mut f = KFake::new();
    f.kat_open_failures = usize::MAX;
    f.kat_open_error = "No such file or directory".into();
    f.kat_open_vanishes = true;
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::InBootloader);
    assert_eq!(open_count(&f), 1, "{e}");
}

/// A missing node that is still on its USB path is still being set up.
#[test]
fn a_missing_katapult_node_still_on_its_path_is_retried() {
    let mut f = KFake::new();
    f.kat_open_failures = 3;
    f.kat_open_error = "No such file or directory".into();
    let ok = run(&mut f).unwrap();
    assert!(ok.contains("ready as 'a'"), "{ok}");
    assert_eq!(open_count(&f), 4);
}

/// Busy (another program holds the node) is retried and named past the bound.
#[test]
fn a_busy_katapult_node_is_retried_and_the_message_names_other_programs() {
    let mut f = KFake::new();
    f.kat_open_failures = usize::MAX;
    f.kat_open_error = "Device or resource busy".into();
    let e = run(&mut f).unwrap_err();
    assert!(open_count(&f) >= 25, "{}", open_count(&f));
    assert!(e.message.to_string().contains("ModemManager"), "{e}");
}

/// An interrupt ends the retry at once.
#[test]
fn an_interrupt_ends_the_katapult_open_retry() {
    let mut f = KFake::new();
    f.kat_open_failures = usize::MAX;
    f.kat_open_interrupts = true;
    let _ = run(&mut f).unwrap_err();
    assert_eq!(open_count(&f), 1);
}

/// The image against the running one on the `katapult` method (K-622,
/// review finding 9): a board that runs an image for another CPU is refused
/// after identify, before the state reads and the bootloader request, and
/// `--force-firmware-change` lets it through.
#[test]
fn another_cpu_is_refused_before_the_bootloader() {
    use kiseki_board::build_word::{LinkCode, Word, join};
    let bl = kiseki_board::model::Bootloader::Kind {
        kind: "katapult".into(),
        offset: 0x2000,
    };
    let word =
        |chip: &str, kib| Word::new(chip, kib, &bl, LinkCode::Usb, "btt-skr-mini-e3-v3.0").encode();
    let want = join(word("STM32G0B1RE", 512), 1);
    let mut f = KFake::new();
    f.app_hash = join(word("STM32H750VB", 128), 1);
    f.back_hash = want;
    let t = || Target {
        build_hash: want,
        ..target()
    };
    let e = run_target(&mut f, t(), Request::default()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused, "{e}");
    assert!(
        e.message.to_string().contains("the board runs STM32H750")
            && e.message.to_string().contains("--force-firmware-change"),
        "{e}"
    );
    assert!(f.logged("identify"), "{:?}", f.log());
    assert!(
        !f.logged("state") && !f.logged("enter") && !f.logged("touch"),
        "{:?}",
        f.log()
    );
    let mut f = KFake::new();
    f.app_hash = join(word("STM32H750VB", 128), 1);
    f.back_hash = want;
    let r = Request {
        force_firmware_change: true,
        ..Request::default()
    };
    run_target(&mut f, t(), r).unwrap();
    assert!(f.logged("say warning: the CPU"), "{:?}", f.log());
}

/// K-735: the pre-check finds and checks the board, then stops before the
/// question: no bootloader request, no Katapult session; the flash after it
/// runs as before.
#[test]
fn precheck_stops_before_the_bootloader_request() {
    kiseki_link::owner::private_lock_dir_for_tests();
    let mut f = KFake::new();
    f.interactive = true;
    let p = plan(target(), Request::default()).unwrap();
    let r = crate::precheck(&p, &mut f).unwrap();
    assert!(r.contains("checks passed, nothing written"), "{r}");
    assert!(f.logged("identify") && f.logged("state"), "{:?}", f.log());
    assert!(
        !f.logged("enter") && !f.logged("open katapult") && !f.logged("ask"),
        "{:?}",
        f.log()
    );
    f.interactive = false;
    assert!(run(&mut f).unwrap().contains("ready as 'a'"));
}

/// K-776: a signal counted before the confirmation (an earlier tool of the
/// run) stops the Katapult flow before the bootloader request.
#[test]
fn an_interrupt_before_the_confirmation_stops_before_the_bootloader_request() {
    let mut f = KFake::new();
    f.s.borrow_mut().interrupted = true;
    let e = run(&mut f).unwrap_err();
    assert!(
        e.message
            .to_string()
            .contains("interrupted: mcu was not reset and nothing was written"),
        "{e}"
    );
    assert_eq!(e.nothing, Some("Nothing was touched."));
    assert!(
        !f.logged("enter")
            && !f.logged("open katapult")
            && !f.logged("ask")
            && !f.log().iter().any(|l| l.contains("Resetting into")),
        "{:?}",
        f.log()
    );
}

/// The request of a run on a board that runs other firmware without a
/// terminal: named by --port, its unknown state accepted, its unchecked
/// identity accepted by --port with --yes (the shared rule, confirm.rs).
fn other_fw() -> Request {
    Request {
        port: Some("/dev/ttyACM0".into()),
        accept_unknown_state: true,
        yes: true,
        ..Request::default()
    }
}

/// K-929 (user decision 2026-12-16): a board on USB that answers neither
/// as Kiseki (no Identify reply) nor as Katapult (another firmware, e.g.
/// Klipper) gets the 1200-baud touch directly, no bootloader request, and
/// is then written through the Katapult that appears on its USB path.
#[test]
fn a_board_that_runs_other_firmware_is_reset_by_the_touch_and_written() {
    let mut f = KFake::new();
    f.silent = true;
    let ok = run_with(&mut f, other_fw()).unwrap();
    assert!(ok.contains("ready as 'a'"), "{ok}");
    assert_eq!(f.dev().image(3000), image().as_slice());
    let log = f.log();
    let pos = |p: &str| log.iter().position(|l| l.starts_with(p)).unwrap();
    assert!(!f.logged("enter") && !f.logged("state"), "{log:?}");
    assert!(pos("identify") < pos("touch /dev/ttyACM0"));
    assert!(pos("touch /dev/ttyACM0") < pos("open katapult /dev/ttyACM1"));
    for want in [
        "State unknown: /dev/ttyACM0 does not answer Identify",
        "/dev/ttyACM0 does not answer Identify and is not in Katapult",
        "Which board is on /dev/ttyACM0 is not checked",
        "No other host (Klipper or another) may be using this board",
    ] {
        assert!(log.iter().any(|l| l.contains(want)), "{want}: {log:?}");
    }
    // The notice comes before the touch.
    let notice = log
        .iter()
        .position(|l| l.contains("No other host"))
        .unwrap();
    assert!(notice < pos("touch"));
}

/// No Katapult appears after the touch: fails, nothing written, and says
/// to switch the board off (it may sit in its ROM loader, decision 9), or
/// that its firmware may not reset on the touch.
#[test]
fn a_touch_without_katapult_fails_with_nothing_written() {
    let mut f = KFake::new();
    f.silent = true;
    f.touch_resets = false;
    let e = run_with(&mut f, other_fw()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    let m = e.message.to_string();
    assert!(
        m.contains("nothing was written")
            && m.contains("Switch the board's power off now")
            && m.contains("does not reset on the 1200-baud touch"),
        "{m}"
    );
    assert!(f.logged("touch /dev/ttyACM0"));
    assert!(!f.logged("open katapult"), "{:?}", f.log());
    assert!(f.dev().commands.is_empty());
}

/// A port another process holds (busy: an exclusive open, such as another
/// firmware's host) is refused, at the first open as at the touch; nothing
/// is tried harder and nothing is written.
#[test]
fn a_port_another_process_holds_is_refused() {
    let mut f = KFake::new();
    f.open_error = Some("Device or resource busy".into());
    let e = run_with(&mut f, other_fw()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    let m = e.message.to_string();
    assert!(m.contains("another process holds the port"), "{m}");
    assert!(m.contains("Klipper"), "{m}");
    assert!(!f.logged("identify") && !f.logged("touch"), "{:?}", f.log());
    assert_eq!(
        f.log().iter().filter(|l| l.starts_with("open ")).count(),
        1,
        "{:?}",
        f.log()
    );

    // Another process's flock (serialport's exclusive lock): the same
    // refusal, never a --dead-board help (review finding 4).
    let mut f = KFake::new();
    f.open_error = Some("Unable to acquire exclusive lock on serial port".into());
    let e = run_with(&mut f, other_fw()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    let m = e.message.to_string();
    assert!(m.contains("another process holds the port"), "{m}");
    assert!(!m.contains("--dead-board"), "{m}");
    assert!(!f.logged("identify") && !f.logged("touch"), "{:?}", f.log());
    // Any other open failure: refused, no --dead-board help either.
    let mut f = KFake::new();
    f.open_error = Some("Permission denied".into());
    let e = run_with(&mut f, other_fw()).unwrap_err();
    let m = e.message.to_string();
    assert!(
        m.contains("Permission denied") && m.contains("dialout"),
        "{m}"
    );
    assert!(!m.contains("--dead-board"), "{m}");

    let mut f = KFake::new();
    f.silent = true;
    f.touch = Err("/dev/ttyACM0: Unable to acquire exclusive lock on serial port".into());
    let e = run_with(&mut f, other_fw()).unwrap_err();
    assert!(
        e.message
            .to_string()
            .contains("another process holds the port"),
        "{e}"
    );
    assert!(f.dev().commands.is_empty());

    // Taken between the Identify and the touch.
    let mut f = KFake::new();
    f.silent = true;
    f.touch = Err("/dev/ttyACM0: Device or resource busy".into());
    let e = run_with(&mut f, other_fw()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message
            .to_string()
            .contains("another process holds the port"),
        "{e}"
    );
    assert_eq!(f.log().iter().filter(|l| l.starts_with("touch")).count(), 1);
    assert!(!f.logged("open katapult"));
    assert!(f.dev().commands.is_empty());
}

/// The state is unknown, so the unknown-state confirmation applies: no
/// terminal and no --accept-unknown-state (--yes does not accept it) is
/// refused before the touch; a terminal is asked, and a no stops it; the
/// pre-check sends nothing.
#[test]
fn the_touch_of_other_firmware_needs_the_unknown_state_confirmed() {
    let base = || KFake {
        silent: true,
        ..KFake::new()
    };
    let port = || Request {
        port: Some("/dev/ttyACM0".into()),
        ..Request::default()
    };
    // No terminal, no flag; --yes alone does not do.
    for r in [
        port(),
        Request {
            yes: true,
            ..port()
        },
    ] {
        let yes = r.yes;
        let mut f = base();
        let e = run_with(&mut f, r).unwrap_err();
        assert_eq!(e.kind, ExitKind::Refused);
        let m = e.message.to_string();
        assert!(
            m.contains("state unknown") && m.contains("--accept-unknown-state"),
            "{m}"
        );
        // Every flag the run needs is named at once (K-929).
        assert_eq!(m.contains("--port /dev/ttyACM0 --yes"), !yes, "{m}");
        assert!(!f.logged("touch"), "{:?}", f.log());
    }
    // A terminal: asked once; no stops before the touch.
    let mut f = base();
    f.interactive = true;
    f.answer = false;
    let e = run_with(&mut f, port()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert_eq!(f.log().iter().filter(|l| l.starts_with("ask")).count(), 1);
    assert!(!f.logged("touch"), "{:?}", f.log());
    // Yes: written.
    let mut f = base();
    f.interactive = true;
    run_with(&mut f, port()).unwrap();
    assert_eq!(f.log().iter().filter(|l| l.starts_with("ask")).count(), 1);
    assert!(f.logged("touch /dev/ttyACM0"));
    // --accept-unknown-state on a terminal still asks before the reset
    // (without --yes), as on the other paths.
    let mut f = base();
    f.interactive = true;
    f.answer = false;
    run_with(
        &mut f,
        Request {
            yes: false,
            ..other_fw()
        },
    )
    .unwrap_err();
    assert_eq!(f.log().iter().filter(|l| l.starts_with("ask")).count(), 1);
    assert!(!f.logged("touch"), "{:?}", f.log());
    // --accept-unknown-state --port --yes on a terminal: no question.
    let mut f = base();
    f.interactive = true;
    run_with(&mut f, other_fw()).unwrap();
    assert!(!f.logged("ask") && f.logged("touch"), "{:?}", f.log());

    // The pre-check: passes, nothing sent but the Identify.
    kiseki_link::owner::private_lock_dir_for_tests();
    let mut f = base();
    let p = plan(target(), other_fw()).unwrap();
    let r = crate::precheck(&p, &mut f).unwrap();
    assert!(r.contains("checks passed, nothing written"), "{r}");
    assert!(!f.logged("touch") && !f.logged("ask"), "{:?}", f.log());
    // Without --yes and no terminal the pre-check refuses (identity).
    let mut f = base();
    let p = plan(
        target(),
        Request {
            yes: false,
            ..other_fw()
        },
    )
    .unwrap();
    let e = crate::precheck(&p, &mut f).unwrap_err();
    assert!(
        e.message.to_string().contains("identity not checked"),
        "{e}"
    );
}

/// Review finding 1 (K-929): the identity of a board that did not answer
/// Identify is not checked, so the shared rule (confirm.rs, user decision
/// 2026-12-02) applies: without a terminal, --accept-unknown-state is not
/// enough, the run needs --port with --yes; nothing is touched before.
#[test]
fn the_touch_of_other_firmware_needs_port_and_yes_without_a_terminal() {
    let mut f = KFake::new();
    f.silent = true;
    assert!(!f.interactive);
    let e = run_with(
        &mut f,
        Request {
            yes: false,
            ..other_fw()
        },
    )
    .unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    let m = e.message.to_string();
    assert!(
        m.contains("identity not checked") && m.contains("--port /dev/ttyACM0 --yes"),
        "{m}"
    );
    assert!(!f.logged("touch") && !f.logged("ask"), "{:?}", f.log());
    assert!(
        f.log()
            .iter()
            .any(|l| l.contains("Which board is on /dev/ttyACM0 is not checked")),
        "{:?}",
        f.log()
    );
    // With --yes: no question, and the flags are said.
    let mut f = KFake::new();
    f.silent = true;
    run_with(&mut f, other_fw()).unwrap();
    assert!(
        f.logged("say --yes with --port /dev/ttyACM0: continuing"),
        "{:?}",
        f.log()
    );
    assert!(!f.logged("ask"));
}

/// User decision 2026-12-16 (review finding 2): a board found by its
/// Kiseki id (its USB serial number) that does not answer Identify (a
/// Kiseki image that hangs) is touched too, under the same rules: without
/// a terminal it needs --port with --yes (not given here: refused before
/// the touch); on a terminal it is asked once, even with --yes.
#[test]
fn a_board_found_by_its_id_that_does_not_answer_is_touched_when_confirmed() {
    let by_id = || Request {
        accept_unknown_state: true,
        yes: true,
        ..Request::default()
    };
    let mut f = KFake::new();
    f.silent = true;
    let e = run_with(&mut f, by_id()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    let m = e.message.to_string();
    assert!(
        m.contains("identity not checked") && m.contains("--port"),
        "{m}"
    );
    assert!(!f.logged("touch"), "{:?}", f.log());
    // A terminal: one question, then touched and written.
    let mut f = KFake::new();
    f.silent = true;
    f.interactive = true;
    let ok = run_with(&mut f, by_id()).unwrap();
    assert!(ok.contains("ready as 'a'"), "{ok}");
    assert_eq!(f.log().iter().filter(|l| l.starts_with("ask")).count(), 1);
    let log = f.log();
    assert!(
        log.iter()
            .any(|l| l.contains("has its Kiseki id but does not answer Identify")),
        "{log:?}"
    );
    let pos = |p: &str| log.iter().position(|l| l.starts_with(p)).unwrap();
    assert!(pos("ask") < pos("touch /dev/ttyACM0"));
    // A no stops it before the touch.
    let mut f = KFake::new();
    f.silent = true;
    f.interactive = true;
    f.answer = false;
    run_with(&mut f, by_id()).unwrap_err();
    assert!(!f.logged("touch"), "{:?}", f.log());
}

/// Review finding 3: a USB-to-UART adapter (ttyUSB, FTDI, CH340) is never
/// touched: Katapult cannot appear behind it, and its DTR may reset the
/// board behind it. Refused before anything but the Identify is sent; a
/// port whose driver is unknown likewise.
#[test]
fn a_usb_serial_adapter_is_not_touched() {
    for driver in [Some("ftdi_sio"), Some("ch341"), None] {
        let mut f = KFake::new();
        f.silent = true;
        f.driver = driver.map(Into::into);
        let e = run_with(&mut f, other_fw()).unwrap_err();
        assert_eq!(e.kind, ExitKind::Refused);
        let m = e.message.to_string();
        assert!(
            m.contains("not the board's own USB") && m.contains("not cdc_acm"),
            "{m}"
        );
        assert!(m.contains("enter Katapult by hand"), "{m}");
        assert!(!f.logged("touch") && !f.logged("ask"), "{:?}", f.log());
    }
}

/// --dead-board stays refused for the katapult method; its message names
/// --port for a board that runs other firmware.
#[test]
fn dead_board_stays_refused_for_katapult_and_names_port() {
    let e = plan(
        target(),
        Request {
            dead_board: true,
            ..Request::default()
        },
    )
    .unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    let m = e.message.to_string();
    assert!(m.contains("other firmware") && m.contains("--port"), "{m}");
}

// ---------------------------------------------------------------- backup

fn backup_dir(name: &str) -> PathBuf {
    crate::backup::test_dir(&format!("usb-{name}"))
}

fn backup_req(dir: &Path) -> Request {
    crate::backup::test_request(dir, "mcu")
}

fn run_backup(f: &mut KFake, t: Target, r: Request) -> Result<String, Failure> {
    kiseki_link::owner::private_lock_dir_for_tests();
    let mut p = plan(t, r)?;
    p.timeouts.come_back = Duration::from_secs(2);
    p.timeouts.bootloader = Duration::from_secs(3);
    crate::backup(&p, f)
}

fn set_flash(f: &KFake, at: usize, bytes: &[u8]) {
    let mut s = f.s.borrow_mut();
    let dev = &mut s.port.as_mut().unwrap().dev;
    dev.flash[at..at + bytes.len()].copy_from_slice(bytes);
}

fn record_of(path: &Path) -> crate::backup::BackupRecord {
    crate::backup::test_record(path)
}

const WINDOW: usize = 504 * 1024;

/// The whole window is read, block by block, never past the board file's
/// flash end; the raw file is the flash up to its last block that is not
/// erased (a gap of 0xFF inside is kept); the record's sha256 is the raw
/// file's; nothing is written; the board comes back as the Kiseki image it
/// ran.
#[test]
fn backup_reads_the_whole_window_and_the_board_comes_back() {
    let dir = backup_dir("usb-kiseki");
    let mut f = KFake::new();
    f.back_hash = OLD;
    // the old image (0x11 x 4096), a gap, stale data near the end
    set_flash(&f, WINDOW - 256, &[0x22; 70]);
    let ok = run_backup(&mut f, target(), backup_req(&dir)).unwrap();
    assert!(ok.contains("Backup of mcu written"), "{ok}");
    assert!(ok.contains("ready as 'a'"), "{ok}");
    let dev = f.dev();
    assert!(dev.completed);
    assert!(!dev.commands.contains(&0x12), "a SEND_BLOCK was sent");
    assert!(!dev.commands.contains(&0x13), "an EOF was sent");
    let end = 0x0808_0000u32;
    assert_eq!(dev.read_addrs.len(), WINDOW / 64);
    assert!(dev.read_addrs.iter().all(|&a| (START..end).contains(&a)));
    assert_eq!(dev.read_addrs.first(), Some(&START));
    assert_eq!(dev.read_addrs.last(), Some(&(end - 64)));
    let bin = std::fs::read(dir.join("mcu.bin")).unwrap();
    // the 0x22 run ends 186 bytes before the window's end: its block is
    // the last one kept
    let kept = (WINDOW - 256 + 70).div_ceil(64) * 64;
    assert_eq!(bin.len(), kept);
    assert_eq!(bin.as_slice(), &dev.flash[..kept]);
    let r = record_of(&dir.join("mcu.backup.kdl"));
    assert_eq!(r.sha256, crate::backup::sha256_hex(&bin));
    assert_eq!(r.length, bin.len() as u64);
    assert_eq!(r.window_end, end);
    assert_eq!(r.stopped, None);
    assert_eq!(r.katapult.app_start, START);
    assert_eq!(r.family, "stm32g0b1");
    assert_eq!(r.config.as_deref(), Some("printer.kdl"));
    assert_eq!(
        r.ran,
        crate::backup::Ran::Kiseki {
            device_id: "a".into(),
            build_hash: OLD,
            image_id: kiseki_proto::ImageId::NONE,
        }
    );
    assert_eq!(
        r.link,
        crate::backup::LinkRec::Usb {
            usb_path: Some("1-1.3".into()),
            usb_id: None,
            serial: None,
            katapult_serial: Some("KATAPULT0123".into()),
        }
    );
    assert!(!dir.join("mcu.partial.bin").exists());
    assert!(!dir.join("mcu.bin.tmp").exists());
    // the image of another build is not refused: a backup writes none
    assert!(
        !f.log()
            .iter()
            .any(|l| l.contains("--force-firmware-change"))
    );
}

/// Trailing erased blocks are not kept: an image of 4096 bytes in an
/// otherwise erased window is a 4096-byte file.
#[test]
fn backup_trims_the_erased_tail() {
    let dir = backup_dir("usb-trim");
    let mut f = KFake::new();
    f.back_hash = OLD;
    run_backup(&mut f, target(), backup_req(&dir)).unwrap();
    let bin = std::fs::read(dir.join("mcu.bin")).unwrap();
    assert_eq!(bin, vec![0x11; 4096]);
}

/// A board that comes back with another build hash than it ran is a
/// failure after the backup: the files are complete, the message says so.
#[test]
fn backup_come_back_as_another_image_fails_with_the_files_named() {
    let dir = backup_dir("usb-otherhash");
    let mut f = KFake::new();
    let e = run_backup(&mut f, target(), backup_req(&dir)).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    let m = e.message.to_string();
    assert!(m.contains("the backup itself is complete"), "{m}");
    assert!(dir.join("mcu.bin").exists());
}

/// A board file that states one block more flash than the chip has (the
/// simulated Katapult hangs on the unmapped read, assumption 11): the read
/// ends with no reply, what was read is written as the partial pair, and
/// nothing is written to the board.
#[test]
fn backup_past_the_chip_flash_hangs_and_leaves_a_partial_pair() {
    let dir = backup_dir("usb-hang");
    let mut f = KFake::new();
    f.s.borrow_mut().port.as_mut().unwrap().dev.hang_outside = true;
    let mut t = target();
    t.flash_end = 0x0808_0000 + 64;
    let e = run_backup(&mut f, t, backup_req(&dir)).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert_eq!(e.nothing, Some(crate::NOTHING_WRITTEN));
    let m = e.message.to_string();
    assert!(m.contains("ended at 0x08080000"), "{m}");
    assert!(m.contains("power-cycle"), "{m}");
    assert!(m.contains("open question 11"), "{m}");
    let dev = f.dev();
    assert!(dev.hung);
    assert!(!dev.commands.contains(&0x12));
    // the only address past the chip's flash is the board file's last block
    assert_eq!(
        dev.read_addrs.iter().filter(|&&a| a >= 0x0808_0000).count(),
        1
    );
    assert!(!dir.join("mcu.bin").exists());
    let part = std::fs::read(dir.join("mcu.partial.bin")).unwrap();
    assert_eq!(part.len(), WINDOW);
    let r = record_of(&dir.join("mcu.partial.backup.kdl"));
    assert_eq!(r.stopped.as_ref().map(|s| s.0), Some(0x0808_0000));
    assert_eq!(r.sha256, crate::backup::sha256_hex(&part));
}

/// The board lost in the middle of the read (a cut cable): the blocks read
/// are the partial pair, COMPLETE is tried, nothing written.
#[test]
fn backup_of_a_lost_board_leaves_a_partial_pair() {
    let dir = backup_dir("usb-lost");
    let mut f = KFake::new();
    // CONNECT is frame 0; 100 blocks are read before the cable is cut
    f.faults(vec![Fault::CutOff(101)]);
    let e = run_backup(&mut f, target(), backup_req(&dir)).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert_eq!(e.nothing, Some(crate::NOTHING_WRITTEN));
    let m = e.message.to_string();
    assert!(m.contains("ended at 0x08003900"), "{m}");
    let part = std::fs::read(dir.join("mcu.partial.bin")).unwrap();
    assert_eq!(part.len(), 100 * 64);
    let r = record_of(&dir.join("mcu.partial.backup.kdl"));
    assert_eq!(r.stopped.as_ref().map(|s| s.0), Some(START + 100 * 64));
    assert_eq!(r.length, 100 * 64);
    assert!(!dir.join("mcu.bin").exists());
    assert!(!f.dev().commands.contains(&0x12));
}

/// An interrupt during the read: COMPLETE, no file at all.
#[test]
fn backup_interrupted_writes_no_file() {
    let dir = backup_dir("usb-intr");
    let mut f = KFake::new();
    f.s.borrow_mut().interrupt_after = Some(50);
    let e = run_backup(&mut f, target(), backup_req(&dir)).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(e.message.to_string().contains("interrupted"), "{e}");
    assert!(f.dev().completed);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
}

/// Existing files: refused before the board is touched without a terminal
/// or --yes; --yes overwrites; a terminal is asked.
#[test]
fn backup_over_existing_files() {
    let dir = backup_dir("usb-exists");
    std::fs::write(dir.join("mcu.backup.kdl"), "old").unwrap();
    // no terminal, no --yes: refused, nothing touched
    let mut f = KFake::new();
    let e = run_backup(&mut f, target(), backup_req(&dir)).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert_eq!(e.nothing, Some(crate::NOTHING_TOUCHED));
    assert!(e.message.to_string().contains("--yes"), "{e}");
    assert!(
        f.log().iter().all(|l| !l.starts_with("open")),
        "{:?}",
        f.log()
    );
    // a terminal that says no: refused at the question, nothing touched
    let mut f = KFake::new();
    f.interactive = true;
    f.answer = false;
    let e = run_backup(&mut f, target(), backup_req(&dir)).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(f.logged("ask Overwrite?"));
    assert!(!f.logged("open"));
    assert_eq!(std::fs::read(dir.join("mcu.backup.kdl")).unwrap(), b"old");
    // a terminal that says yes: asked, then the flash's own question
    let mut f = KFake::new();
    f.back_hash = OLD;
    f.interactive = true;
    run_backup(&mut f, target(), backup_req(&dir)).unwrap();
    assert!(f.logged("ask Overwrite?"));
    assert!(f.logged("ask Continue?"));
    record_of(&dir.join("mcu.backup.kdl"));
    // --yes: overwritten without a question
    std::fs::write(dir.join("mcu.bin"), "old").unwrap();
    let mut f = KFake::new();
    f.back_hash = OLD;
    let r = Request {
        yes: true,
        ..backup_req(&dir)
    };
    run_backup(&mut f, target(), r).unwrap();
    assert!(!f.logged("ask"));
    assert_eq!(
        std::fs::read(dir.join("mcu.bin")).unwrap(),
        vec![0x11; 4096]
    );
}

/// A board that runs other firmware on its own USB (no answer to
/// Identify): the 1200-baud touch, the read, and the come-back check sees a
/// USB device that is not Katapult on the same USB path.
#[test]
fn backup_of_other_firmware_over_usb() {
    let dir = backup_dir("usb-other");
    let mut f = KFake::new();
    f.silent = true;
    f.other_back = true;
    let r = Request {
        port: Some("/dev/ttyACM0".into()),
        yes: true,
        accept_unknown_state: true,
        ..backup_req(&dir)
    };
    f.app_serial = Some("4B0012AbC".into());
    let ok = run_backup(&mut f, target(), r).unwrap();
    assert!(ok.contains("back on USB 1-1.3 as 1d50:614e"), "{ok}");
    assert!(f.logged("touch /dev/ttyACM0"));
    let r = record_of(&dir.join("mcu.backup.kdl"));
    // K-1187: both USB serial numbers are recorded, for restore's checks
    assert_eq!(
        r.link,
        crate::backup::LinkRec::Usb {
            usb_path: Some("1-1.3".into()),
            usb_id: Some("1d50:614e".into()),
            serial: Some("4B0012AbC".into()),
            katapult_serial: Some("KATAPULT0123".into()),
        }
    );
    assert!(
        matches!(r.ran, crate::backup::Ran::Other { .. }),
        "{:?}",
        r.ran
    );
    // nothing comes back: a failure after the backup
    let dir = backup_dir("usb-other-gone");
    let mut f = KFake::new();
    f.silent = true;
    let r = Request {
        port: Some("/dev/ttyACM0".into()),
        yes: true,
        accept_unknown_state: true,
        ..backup_req(&dir)
    };
    let e = run_backup(&mut f, target(), r).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(e.message.to_string().contains("other than Katapult"), "{e}");
    assert!(dir.join("mcu.bin").exists());
}

/// A board already waiting in Katapult, named by --port: read directly,
/// recorded as `unknown`.
#[test]
fn backup_of_a_waiting_katapult() {
    let dir = backup_dir("usb-waiting");
    let mut f = KFake::new();
    f.s.borrow_mut().phase = Phase::Boot;
    f.other_back = true;
    let r = Request {
        port: Some("/dev/ttyACM1".into()),
        yes: true,
        ..backup_req(&dir)
    };
    run_backup(&mut f, target(), r).unwrap();
    assert!(!f.logged("enter"));
    assert!(!f.logged("touch"));
    let r = record_of(&dir.join("mcu.backup.kdl"));
    assert!(
        matches!(&r.link, crate::backup::LinkRec::Usb { serial: None, katapult_serial: Some(k), .. } if k == "KATAPULT0123"),
        "{:?}",
        r.link
    );
    assert!(
        matches!(r.ran, crate::backup::Ran::Unknown { .. }),
        "{:?}",
        r.ran
    );
}

/// A board flashed without Katapult has no backup.
#[test]
fn backup_needs_katapult() {
    let dir = backup_dir("usb-nokat");
    let mut f = KFake::new();
    let mut t = target();
    t.bootloader = "none".into();
    let e = run_backup(&mut f, t, backup_req(&dir)).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.to_string().contains("through Katapult"), "{e}");
}

/// The window is read inside the board file's range for every block size
/// that divides it, aligned, the last block ending at the flash end.
#[test]
fn backup_window_bound_for_other_block_sizes() {
    let end = 0x0808_0000u32;
    for bs in [16u32, 32, 64, 4] {
        let dir = backup_dir(&format!("bs-{bs}"));
        let mut f = KFake::new();
        f.back_hash = OLD;
        f.s.borrow_mut().port.as_mut().unwrap().dev.info.block_size = bs;
        f.s.borrow_mut().port.as_mut().unwrap().dev.hang_outside = true;
        let r = run_backup(&mut f, target(), backup_req(&dir));
        let dev = f.dev();
        assert!(
            r.is_ok(),
            "bs {bs}: {:?}",
            r.err().map(|e| e.message.to_string())
        );
        assert!(!dev.hung, "bs {bs}: hung");
        assert_eq!(dev.read_addrs.len(), WINDOW / bs as usize, "bs {bs}");
        assert_eq!(dev.read_addrs.last(), Some(&(end - bs)), "bs {bs}");
        assert!(
            dev.read_addrs
                .iter()
                .all(|&a| a >= START && a + bs <= end && (a - START).is_multiple_of(bs))
        );
        let bin = std::fs::read(dir.join("mcu.bin")).unwrap();
        assert_eq!(bin.len() % bs as usize, 0, "bs {bs}: whole blocks");
        assert_eq!(&bin[..4096], &[0x11; 4096][..]);
    }
}

/// A block size that does not divide the window: refused after CONNECT, no
/// block requested, COMPLETE, no file.
#[test]
fn backup_refuses_a_block_size_that_does_not_divide_the_window() {
    for bs in [20u32, 60, 100, 108] {
        let dir = backup_dir(&format!("bsx-{bs}"));
        let mut f = KFake::new();
        f.back_hash = OLD;
        f.s.borrow_mut().port.as_mut().unwrap().dev.info.block_size = bs;
        let e = run_backup(&mut f, target(), backup_req(&dir)).unwrap_err();
        let dev = f.dev();
        assert!(dev.read_addrs.is_empty(), "bs {bs}");
        assert!(dev.completed);
        assert_eq!(e.nothing, Some(crate::NOTHING_WRITTEN));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    }
}

/// A complete backup replaces what the question covered: the partial pair
/// of an earlier run is gone, the notice said so.
#[test]
fn a_complete_backup_removes_the_stale_partial_pair() {
    let dir = backup_dir("stale-partial");
    std::fs::write(dir.join("mcu.partial.bin"), "stale").unwrap();
    std::fs::write(dir.join("mcu.partial.backup.kdl"), "stale").unwrap();
    let mut f = KFake::new();
    f.back_hash = OLD;
    let r = Request {
        yes: true,
        ..backup_req(&dir)
    };
    run_backup(&mut f, target(), r).unwrap();
    assert!(dir.join("mcu.bin").exists());
    assert!(!dir.join("mcu.partial.bin").exists());
    assert!(!dir.join("mcu.partial.backup.kdl").exists());
}

/// A read that fails leaves an earlier complete pair alone and says so.
#[test]
fn a_partial_pair_keeps_the_earlier_complete_one() {
    let dir = backup_dir("keep-complete");
    std::fs::write(dir.join("mcu.bin"), "earlier").unwrap();
    std::fs::write(dir.join("mcu.backup.kdl"), "earlier").unwrap();
    let mut f = KFake::new();
    f.faults(vec![Fault::CutOff(101)]);
    let r = Request {
        yes: true,
        ..backup_req(&dir)
    };
    let e = run_backup(&mut f, target(), r).unwrap_err();
    assert!(
        e.message.to_string().contains("earlier backup"),
        "{}",
        e.message
    );
    assert_eq!(std::fs::read(dir.join("mcu.bin")).unwrap(), b"earlier");
    assert!(dir.join("mcu.partial.bin").exists());
}

/// A dangling symbolic link at `--out` is a file in the way, not free.
#[cfg(unix)]
#[test]
fn a_dangling_symlink_counts_as_an_existing_file() {
    let dir = backup_dir("dangling");
    std::os::unix::fs::symlink(dir.join("nowhere"), dir.join("mcu.bin")).unwrap();
    let mut f = KFake::new();
    let e = run_backup(&mut f, target(), backup_req(&dir)).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.to_string().contains("mcu.bin"), "{}", e.message);
    assert!(!dir.join("nowhere").exists());
}

// ----------------------------------------------------- automatic backup (S3)

/// A flash request with the automatic backup into `dir`.
pub(crate) fn auto_req(dir: &Path) -> Request {
    Request {
        auto_backup: Some(crate::AutoBackup {
            dir: dir.to_path_buf(),
            taken: "2026-12-19T10:22:31Z".into(),
            tool: "ks-fw test".into(),
            config: Some("printer.kdl".into()),
        }),
        ..Request::default()
    }
}

/// `other_fw()` with the automatic backup into `dir`.
fn other_auto(dir: &Path) -> Request {
    Request {
        auto_backup: auto_req(dir).auto_backup,
        ..other_fw()
    }
}

/// The automatic backup's files in `dir`.
const AUTO_BIN: &str = "mcu-20261219T102231Z.bin";
const AUTO_REC: &str = "mcu-20261219T102231Z.backup.kdl";

/// The position of the first SEND_BLOCK among the commands, and the
/// position of the last REQUEST_BLOCK before it.
fn sends_after_reads(dev: &SimKatapult) -> (usize, usize) {
    let c = &dev.commands;
    let first_send = c.iter().position(|&k| k == 0x12).unwrap();
    (first_send, c.len())
}

/// A board running other firmware (USB, the touch): its whole window is
/// read into the backup pair before the first block is written, in the
/// same Katapult session (one CONNECT); the pair holds the old firmware
/// and is complete before the first SEND_BLOCK; then the flash goes on.
#[test]
fn flash_backs_up_other_firmware_before_the_first_write() {
    let dir = backup_dir("auto-other").join("backups");
    let mut f = KFake::new();
    f.silent = true;
    let old = f.dev().flash.clone();
    let ok = run_with(&mut f, other_auto(&dir)).unwrap();
    assert!(ok.contains("ready as 'a'"), "{ok}");
    let dev = f.dev();
    assert_eq!(dev.image(3000), image().as_slice());
    // one session: one CONNECT; every read of the window before the first
    // SEND_BLOCK
    let n = |k| dev.commands.iter().filter(|&&c| c == k).count();
    assert_eq!(n(0x11), 1);
    let (first_send, _) = sends_after_reads(&dev);
    let reads_before = dev.commands[..first_send]
        .iter()
        .filter(|&&c| c == 0x14)
        .count();
    // the first block, the window, then the read-back check's two blocks
    assert_eq!(reads_before, 1 + WINDOW / 64 + 2);
    assert!(
        dev.read_addrs
            .iter()
            .all(|&a| (START..0x0808_0000).contains(&a))
    );
    let bin = std::fs::read(dir.join(AUTO_BIN)).unwrap();
    assert_eq!(bin, old[..4096].to_vec());
    let r = record_of(&dir.join(AUTO_REC));
    assert_eq!(r.sha256, crate::backup::sha256_hex(&bin));
    assert_eq!(r.device.as_deref(), Some("mcu"));
    assert_eq!(r.config.as_deref(), Some("printer.kdl"));
    assert!(
        matches!(r.ran, crate::backup::Ran::Other { .. }),
        "{:?}",
        r.ran
    );
    // the notice before the confirmation names the file
    let log = f.log();
    let pos = |p: &str| log.iter().position(|l| l.contains(p)).unwrap();
    assert!(pos("before the write (unless its first block is erased") < pos("touch /dev/ttyACM0"));
    assert!(
        log.iter().any(|l| l.contains("Backed up 4096 bytes")),
        "{log:?}"
    );
}

/// A board that answers as Kiseki is not backed up: its image is
/// rebuildable. Nothing is read beyond the read-back check, no directory is
/// made.
#[test]
fn flash_does_not_back_up_a_kiseki_board() {
    let dir = backup_dir("auto-kiseki").join("backups");
    let mut f = KFake::new();
    run_with(&mut f, auto_req(&dir)).unwrap();
    assert!(!dir.exists());
    let dev = f.dev();
    let (first_send, _) = sends_after_reads(&dev);
    assert_eq!(&dev.commands[..first_send], &[0x11, 0x14, 0x14]);
}

/// A board already waiting in Katapult is backed up (decision 4).
#[test]
fn flash_backs_up_a_waiting_katapult() {
    let dir = backup_dir("auto-waiting");
    let mut f = KFake::new();
    f.s.borrow_mut().phase = Phase::Boot;
    let r = Request {
        port: Some("/dev/ttyACM1".into()),
        yes: true,
        ..auto_req(&dir)
    };
    run_with(&mut f, r).unwrap();
    assert_eq!(std::fs::read(dir.join(AUTO_BIN)).unwrap(), vec![0x11; 4096]);
    let r = record_of(&dir.join(AUTO_REC));
    assert!(
        matches!(r.ran, crate::backup::Ran::Unknown { .. }),
        "{:?}",
        r.ran
    );
}

/// A board whose first block reads erased has nothing to keep: no file, a
/// note, and the flash goes on.
#[test]
fn flash_skips_the_backup_of_an_erased_board() {
    let dir = backup_dir("auto-erased");
    let mut f = KFake::new();
    f.silent = true;
    set_flash(&f, 0, &[0xFF; 64]);
    run_with(&mut f, other_auto(&dir)).unwrap();
    assert!(!dir.join(AUTO_BIN).exists());
    assert!(
        f.log()
            .iter()
            .any(|l| l.contains("No backup: the first block"))
    );
    let dev = f.dev();
    let (first_send, _) = sends_after_reads(&dev);
    // only the first block was read for the backup
    assert_eq!(&dev.commands[..first_send], &[0x11, 0x14, 0x14, 0x14]);
}

/// The link lost during the backup's read: COMPLETE, the flash refused,
/// no SEND_BLOCK, no file (not even a partial one).
#[test]
fn a_backup_that_fails_refuses_the_flash_with_nothing_written() {
    let dir = backup_dir("auto-cut");
    let mut f = KFake::new();
    f.silent = true;
    f.faults(vec![Fault::CutOff(60)]);
    let e = run_with(&mut f, other_auto(&dir)).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert_eq!(e.nothing, Some(crate::NOTHING_WRITTEN));
    let m = e.message.to_string();
    assert!(m.contains("no backup file was written"), "{m}");
    assert!(m.contains("--no-backup"), "{m}");
    let dev = f.dev();
    assert!(!dev.commands.contains(&0x12));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
}

/// The pair cannot be put in place (a file of that name appeared after the
/// checks, during the reset): COMPLETE is sent, no SEND_BLOCK, the file
/// there is kept, and the data read stays in the temporary files.
#[test]
fn a_backup_that_cannot_be_stored_refuses_the_flash() {
    let dir = backup_dir("auto-store");
    let mut f = KFake::new();
    f.silent = true;
    f.touch_writes = Some(dir.join(AUTO_BIN));
    let e = run_with(&mut f, other_auto(&dir)).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert_eq!(e.nothing, Some(crate::NOTHING_WRITTEN));
    let dev = f.dev();
    assert!(dev.completed);
    assert!(!dev.commands.contains(&0x12));
    assert_eq!(std::fs::read(dir.join(AUTO_BIN)).unwrap(), b"theirs");
    let tmp: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".tmp"))
        .collect();
    assert!(!tmp.is_empty(), "the data read is kept");
}

/// A backup name taken before the run (either file of the pair): refused
/// before the board is touched.
#[test]
fn a_taken_backup_name_refuses_before_the_reset() {
    for (i, name) in [AUTO_BIN, AUTO_REC].into_iter().enumerate() {
        let dir = backup_dir(&format!("auto-taken-{i}"));
        std::fs::write(dir.join(name), "theirs").unwrap();
        let mut f = KFake::new();
        f.silent = true;
        let e = run_with(&mut f, other_auto(&dir)).unwrap_err();
        assert_eq!(e.kind, ExitKind::Refused, "{e}");
        let m = e.message.to_string();
        assert!(m.contains("exists already") && m.contains(name), "{m}");
        assert!(!f.logged("touch"));
        assert!(f.dev().commands.is_empty());
        assert_eq!(std::fs::read(dir.join(name)).unwrap(), b"theirs");
    }
}

/// The pre-check (`--check`, and the pass of a run of every device)
/// checks the backup directory too: an unwritable one is found before any
/// board is touched.
#[test]
fn the_precheck_checks_the_backup_directory() {
    let d = backup_dir("auto-precheck");
    let file = d.join("a-file");
    std::fs::write(&file, "x").unwrap();
    let mut f = KFake::new();
    f.silent = true;
    kiseki_link::owner::private_lock_dir_for_tests();
    let p = plan(target(), other_auto(&file.join("backups"))).unwrap();
    let e = crate::precheck(&p, &mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.to_string().contains("--backup-dir"), "{e}");
    assert!(!f.logged("touch"));
    let p = plan(target(), other_auto(&d.join("ok"))).unwrap();
    crate::precheck(&p, &mut f).unwrap();
    assert!(!f.logged("touch"));
}

/// An interrupt during the backup's read: COMPLETE, refused, nothing
/// written, no file.
#[test]
fn a_backup_interrupted_refuses_the_flash() {
    let dir = backup_dir("auto-intr");
    let mut f = KFake::new();
    f.silent = true;
    f.s.borrow_mut().interrupt_after = Some(40);
    let e = run_with(&mut f, other_auto(&dir)).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(e.message.to_string().contains("interrupted"), "{e}");
    let dev = f.dev();
    assert!(dev.completed);
    assert!(!dev.commands.contains(&0x12));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
}

/// A backup directory that cannot be made: refused before the board is
/// touched (no touch, no Katapult).
#[test]
fn an_unwritable_backup_directory_refuses_before_the_reset() {
    let d = backup_dir("auto-unwritable");
    let file = d.join("a-file");
    std::fs::write(&file, "x").unwrap();
    let mut f = KFake::new();
    f.silent = true;
    let e = run_with(&mut f, other_auto(&file.join("backups"))).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.to_string().contains("--backup-dir"), "{e}");
    assert!(!f.logged("touch"));
    assert!(f.dev().commands.is_empty());
}

/// `--no-backup`: a notice before the confirmation, no read, no file.
#[test]
fn no_backup_writes_without_reading() {
    let mut f = KFake::new();
    f.silent = true;
    let r = Request {
        no_backup: true,
        ..other_fw()
    };
    run_with(&mut f, r).unwrap();
    assert!(f.log().iter().any(|l| l.contains("(--no-backup)")));
    let dev = f.dev();
    let (first_send, _) = sends_after_reads(&dev);
    assert_eq!(&dev.commands[..first_send], &[0x11, 0x14, 0x14]);
}

/// `--dry-run` names the backup files, or says there is none. The time is
/// not in it: the same flash planned later gives the same text.
#[test]
fn dry_run_names_the_backup() {
    let dir = PathBuf::from("/b");
    let mut r = auto_req(&dir);
    let d = plan(target(), r.clone()).unwrap().describe();
    assert!(d.contains("/b/mcu-<UTC time>.bin"), "{d}");
    r.auto_backup.as_mut().unwrap().taken = "2026-12-19T10:22:34Z".into();
    assert_eq!(plan(target(), r).unwrap().describe(), d);
    let p = plan(
        target(),
        Request {
            no_backup: true,
            ..Request::default()
        },
    )
    .unwrap();
    assert!(p.describe().contains("none (--no-backup)"));
    let p = plan(target(), Request::default()).unwrap();
    assert!(!p.describe().contains("  backup "));
}

// ------------------------------------- Klipper identify before the touch (K-1171)

/// A USB board running Klipper for this chip (`identify` from a start
/// sequence other than 0): the dictionary is read with `identify` only,
/// the confirmation names Klipper, that no Klipper host may run and that
/// Katapult must be installed; then the touch, the backup recorded as
/// Klipper, and the write.
#[test]
fn a_klipper_usb_board_is_identified_before_the_touch() {
    let dir = backup_dir("k1171-ok");
    let mut f = KFake::new();
    f.silent = true;
    f.klipper =
        crate::klipper_sim::KlipperBoard::new(crate::klipper_sim::usb_dict("stm32g0b1xx"), 6);
    let ok = run_with(&mut f, other_auto(&dir)).unwrap();
    assert!(ok.contains("ready as 'a'"), "{ok}");
    let b = f.klipper.borrow();
    assert!(!b.shut_down);
    assert!(
        !b.ids.is_empty() && b.ids.iter().all(|&i| i == 1),
        "{:?}",
        b.ids
    );
    let log = f.log();
    let pos = |p: &str| log.iter().position(|l| l.contains(p)).unwrap();
    assert!(pos("open klipper /dev/ttyACM0") < pos("touch /dev/ttyACM0"));
    for want in [
        "runs Klipper v0.13.0-42-gabc (MCU `stm32g0b1xx`)",
        "No Klipper host may run for this board",
        "Katapult must be installed on it, its application starting at 0x08002000",
        "powers a heater",
    ] {
        assert!(pos(want) < pos("touch /dev/ttyACM0"), "{want}");
    }
    let r = record_of(&dir.join(AUTO_REC));
    assert_eq!(
        r.ran,
        crate::backup::Ran::Klipper {
            evidence: "/dev/ttyACM0 answers Klipper's identify: app Klipper".into(),
            version: Some("v0.13.0-42-gabc".into()),
            mcu: Some("stm32g0b1xx".into()),
        }
    );
}

/// Klipper for another chip: refused before the touch, nothing sent but
/// identify.
#[test]
fn a_klipper_usb_board_for_another_chip_is_refused() {
    let mut f = KFake::new();
    f.silent = true;
    f.klipper =
        crate::klipper_sim::KlipperBoard::new(crate::klipper_sim::usb_dict("stm32h723xx"), 0);
    let e = run_with(&mut f, other_fw()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    let m = e.message.to_string();
    assert!(
        m.contains("reports MCU `stm32h723xx`") && m.contains("another board"),
        "{m}"
    );
    assert!(!f.logged("touch"));
    assert!(f.klipper.borrow().ids.iter().all(|&i| i == 1));
    assert!(f.dev().commands.is_empty());
}

/// A dictionary without `app`: not taken as Klipper, refused.
#[test]
fn a_klipper_usb_board_without_app_is_refused() {
    let mut f = KFake::new();
    f.silent = true;
    f.klipper = crate::klipper_sim::KlipperBoard::new(
        crate::klipper_sim::uart_dict(None, "stm32g0b1xx", 250_000),
        0,
    );
    let e = run_with(&mut f, other_fw()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.to_string().contains("app (none)"), "{e}");
    assert!(!f.logged("touch"));
}

/// Klipper without Katapult: the touch lands it in the ROM loader; the
/// failure says to switch it off and names the DFU device seen.
#[test]
fn a_klipper_usb_board_without_katapult_says_switch_it_off() {
    let mut f = KFake::new();
    f.silent = true;
    f.touch_resets = false;
    f.rom_after_touch = true;
    f.klipper =
        crate::klipper_sim::KlipperBoard::new(crate::klipper_sim::usb_dict("stm32g0b1xx"), 0);
    let e = run_with(&mut f, other_fw()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    let m = e.message.to_string();
    for want in [
        "nothing was written",
        "The board left Klipper",
        "Switch the board's power off now",
        "seen on USB: 0483:df11 STM32 ROM USB DFU on 1-1.3",
    ] {
        assert!(m.contains(want), "{want}: {m}");
    }
    assert!(!m.contains("does not reset on the 1200-baud touch"), "{m}");
    assert!(f.dev().commands.is_empty());
}

/// A ROM loader on the board's USB path ends the wait for Katapult at
/// once, with the switch-off message, instead of after the bootloader
/// timeout; one on another USB path does not.
#[test]
fn a_rom_loader_on_the_board_path_ends_the_wait_at_once() {
    let mut f = KFake::new();
    f.silent = true;
    f.touch_resets = false;
    f.rom_after_touch = true;
    f.klipper =
        crate::klipper_sim::KlipperBoard::new(crate::klipper_sim::usb_dict("stm32g0b1xx"), 0);
    let t0 = f.clock.now();
    let e = run_with(&mut f, other_fw()).unwrap_err();
    let waited = f.clock.now() - t0;
    assert_eq!(e.kind, ExitKind::Failed);
    let m = e.message.to_string();
    for want in [
        "entered its ROM loader on USB 1-1.3 (0483:df11 STM32 ROM USB DFU on 1-1.3), not Katapult",
        "nothing was written",
        "The board left Klipper",
        "Switch the board's power off now",
    ] {
        assert!(m.contains(want), "{want}: {m}");
    }
    // run_with's bootloader wait is 3 s; the identify before the touch
    // and the touch take well under one.
    assert!(waited < Duration::from_secs(2), "{waited:?}");
    assert!(f.dev().commands.is_empty());
}

/// A Kiseki board asked into Katapult that lands in its ROM loader on its
/// own USB path (no Katapult there): the wait ends at once, and the lines
/// speak of the board, not of Klipper.
#[test]
fn a_kiseki_board_in_its_rom_loader_ends_the_wait_at_once() {
    let mut f = KFake::new();
    f.kat_path = "2-1".into();
    f.rom_after_touch = true;
    let t0 = f.clock.now();
    let e = run(&mut f).unwrap_err();
    let waited = f.clock.now() - t0;
    assert!(f.logged("enter") && !f.logged("touch"));
    let m = e.message.to_string();
    for want in [
        "entered its ROM loader on USB 1-1.3",
        "the board is now in its ROM loader",
        "Switch the board's power off now",
    ] {
        assert!(m.contains(want), "{want}: {m}");
    }
    assert!(!m.contains("Klipper"), "{m}");
    assert!(waited < Duration::from_secs(2), "{waited:?}");
    assert!(f.dev().commands.is_empty());
}

/// Ctrl-C while a touched board does not come back as Katapult: the
/// failure says to switch it off (it may be in its ROM loader), never that
/// its old image is intact. As Klipper and as another firmware. A ROM
/// loader on another USB path does not end the wait; it is listed.
#[test]
fn an_interrupt_after_the_touch_says_switch_it_off() {
    for klipper in [true, false] {
        let mut f = KFake::new();
        f.silent = true;
        f.touch_resets = false;
        f.touch_interrupts = true;
        f.rom_after_touch = true;
        f.rom_path = "2-1";
        if klipper {
            f.klipper = crate::klipper_sim::KlipperBoard::new(
                crate::klipper_sim::usb_dict("stm32g0b1xx"),
                0,
            );
        }
        let e = run_with(&mut f, other_fw()).unwrap_err();
        assert_eq!(e.kind, ExitKind::Failed);
        let m = e.message.to_string();
        for want in [
            "interrupted while waiting",
            "nothing was written",
            "Switch the board's power off now",
            "seen on USB: 0483:df11 STM32 ROM USB DFU on 2-1",
        ] {
            assert!(m.contains(want), "{klipper} {want}: {m}");
        }
        assert_eq!(m.contains("The board left Klipper"), klipper, "{m}");
        assert!(!m.contains("intact"), "{m}");
        assert!(f.dev().commands.is_empty());
    }
}

/// The confirmation before the touch of a board that did not answer
/// Klipper's identify (it may still be a Klipper board that missed it)
/// says that Katapult must be installed and what the ROM loader may do.
#[test]
fn the_touch_without_a_klipper_answer_warns_of_the_rom_loader() {
    let mut f = KFake::new();
    f.silent = true;
    run_with(&mut f, other_fw()).unwrap();
    let log = f.log();
    let warn = log
        .iter()
        .position(|l| {
            l.contains("Katapult must be installed")
                && l.contains("ROM loader")
                && l.contains("heater")
        })
        .unwrap_or_else(|| panic!("{log:#?}"));
    let touch = log.iter().position(|l| l.starts_with("touch")).unwrap();
    assert!(warn < touch, "{log:#?}");
}

/// The pre-check asks Klipper's identify: in a run of every device, a USB
/// Klipper board for another chip is refused before the first device is
/// touched.
#[test]
fn a_klipper_usb_board_for_another_chip_is_refused_before_any_write() {
    let mut f = KFake::new();
    f.silent = true;
    f.klipper =
        crate::klipper_sim::KlipperBoard::new(crate::klipper_sim::usb_dict("stm32g0b1xx"), 0);
    kiseki_link::owner::private_lock_dir_for_tests();
    let first = plan(target(), other_fw()).unwrap();
    let mut t = target();
    t.device = Some("th".into());
    t.id = Some("b".into());
    t.chip = "STM32H723ZG".into();
    let second = plan(t, other_fw()).unwrap();
    let e = crate::flash_every(&[first, second], &mut f).unwrap_err();
    let m = e.message.to_string();
    assert!(m.contains("reports MCU `stm32g0b1xx`"), "{m}");
    assert!(!f.logged("touch"), "{:#?}", f.log());
    assert!(f.dev().commands.is_empty());
    let k = f.klipper.borrow();
    assert!(!k.shut_down && k.ids.iter().all(|&i| i == 1));
}

/// A board that answers as Kiseki is never asked Klipper's identify.
#[test]
fn a_kiseki_board_is_not_asked_klippers_identify() {
    let mut f = KFake::new();
    run(&mut f).unwrap();
    assert!(!f.logged("open klipper"));
    assert!(f.klipper_sent.borrow().is_empty());
}

// ---------------------------------------------------------------- restore

/// A backup pair of `data` in `dir` as `mcu.bin`, recorded as read from
/// the simulated SKR over USB from Klipper (serial numbers `KLIPPER1` and
/// Katapult's `KATAPULT0123`), changed by `tweak`.
pub(crate) fn restore_pair(
    dir: &Path,
    info: crate::katapult::proto::ConnectInfo,
    data: &[u8],
    tweak: impl FnOnce(&mut crate::backup::BackupRecord),
) -> PathBuf {
    let mut rec = crate::backup::BackupRecord {
        taken: "2026-12-19T10:22:31Z".into(),
        tool: "ks-fw test".into(),
        device: Some("mcu".into()),
        config: Some("printer.kdl".into()),
        board: "btt-skr-mini-e3-v3.0".into(),
        chip: "STM32G0B1RE".into(),
        family: "stm32g0b1".into(),
        katapult: info,
        link: crate::backup::LinkRec::Usb {
            usb_path: Some("1-1.3".into()),
            usb_id: Some("1d50:614e".into()),
            serial: Some("KLIPPER1".into()),
            katapult_serial: Some("KATAPULT0123".into()),
        },
        uid_hash: None,
        ran: crate::backup::Ran::Klipper {
            evidence: "test".into(),
            version: Some("v0.13.0".into()),
            mcu: Some("stm32g0b1xx".into()),
        },
        length: data.len() as u64,
        sha256: crate::backup::sha256_hex(data),
        window_end: 0x0808_0000,
        stopped: None,
    };
    tweak(&mut rec);
    let bin = dir.join("mcu.bin");
    crate::backup::store_pair(&bin, &dir.join("mcu.backup.kdl"), data, &rec.to_kdl(), true)
        .unwrap();
    bin
}

fn run_restore(f: &mut KFake, t: Target, file: &Path, r: Request) -> Result<String, Failure> {
    kiseki_link::owner::private_lock_dir_for_tests();
    let spec = crate::restore::load(file)?;
    let mut p = plan(
        t,
        Request {
            restore: Some(spec),
            ..r
        },
    )?;
    p.timeouts.come_back = Duration::from_secs(2);
    p.timeouts.bootloader = Duration::from_secs(3);
    crate::restore(&p, f)
}

/// Three pages of Klipper: the second page starts with an all-0xFF block.
fn klipper_image() -> Vec<u8> {
    let mut d = vec![0x5A; 6144];
    d[2048..2048 + 64].fill(0xFF);
    d[4096..].fill(0x7C);
    d
}

/// A board running Kiseki, restored to the Klipper it ran: every block is
/// sent (the all-0xFF block at a page start too, over stale bytes there),
/// each read back and the sha256 compared before COMPLETE; the board comes
/// back as a USB device with the recorded serial number and answers
/// Klipper's identify; flash past the backup is left as it was.
#[test]
fn restore_writes_every_block_and_comes_back_as_klipper() {
    let dir = backup_dir("restore-ok");
    let mut f = KFake::new();
    // stale bytes where the blank block at the second page's start goes,
    // and past the restored length
    set_flash(&f, 2048, &[0x33; 64]);
    set_flash(&f, 6144, &[0x44; 128]);
    f.comes_back = false;
    f.other_back = true;
    f.back_serial = Some("KLIPPER1".into());
    f.klipper =
        crate::klipper_sim::KlipperBoard::new(crate::klipper_sim::usb_dict("stm32g0b1xx"), 0);
    let data = klipper_image();
    let file = restore_pair(&dir, f.dev().info.clone(), &data, |_| {});
    let ok = run_restore(&mut f, target(), &file, Request::default()).unwrap();
    assert!(ok.contains("Restored"), "{ok}");
    assert!(ok.contains("serial number KLIPPER1"), "{ok}");
    assert!(
        ok.contains("answers Klipper's identify: app Klipper"),
        "{ok}"
    );
    let dev = f.dev();
    assert!(dev.completed);
    assert_eq!(&dev.flash[..6144], data.as_slice());
    assert_eq!(&dev.flash[6144..6144 + 128], &[0x44; 128]);
    assert!(dev.block_addrs.contains(&(START + 2048)));
    assert_eq!(dev.block_addrs.len(), 6144 / 64);
    assert_eq!(dev.reerased, 0);
    let n = |k| dev.commands.iter().filter(|&&c| c == k).count();
    assert_eq!(n(0x14), 2 + 96);
    assert!(f.said("the read-back's sha256 is the record's"));
    // the image's build hash is not compared: nothing is refused for it
    assert!(!f.said("--force-firmware-change"));
    let b = f.klipper.borrow();
    assert!(!b.shut_down && b.ids.iter().all(|&i| i == 1));
}

/// A pair that is not whole or not intact is refused before anything is
/// touched.
#[test]
fn a_damaged_pair_is_refused_before_anything() {
    let info = SimKatapult::skr(&[]).info;
    let data = klipper_image();
    type Spoil = fn(&Path);
    let cases: [(&str, Spoil); 4] = [
        ("partner", |d| {
            std::fs::remove_file(d.join("mcu.backup.kdl")).unwrap()
        }),
        ("sha256", |d| {
            let mut b = std::fs::read(d.join("mcu.bin")).unwrap();
            b[10] ^= 1;
            std::fs::write(d.join("mcu.bin"), b).unwrap();
        }),
        ("bytes", |d| {
            std::fs::write(d.join("mcu.bin"), [0u8; 64]).unwrap()
        }),
        ("unknown", |d| {
            let t = std::fs::read_to_string(d.join("mcu.backup.kdl")).unwrap();
            let t = t.replacen("{\n", "{\n    extra 1\n", 1);
            std::fs::write(d.join("mcu.backup.kdl"), t).unwrap();
        }),
    ];
    for (name, spoil) in cases {
        let dir = backup_dir(&format!("restore-bad-{name}"));
        let file = restore_pair(&dir, info.clone(), &data, |_| {});
        spoil(&dir);
        let mut f = KFake::new();
        let e = run_restore(&mut f, target(), &file, Request::default()).unwrap_err();
        assert_eq!(e.kind, ExitKind::Refused, "{name}");
        assert_eq!(e.nothing, Some(crate::NOTHING_TOUCHED), "{name}");
        assert!(
            e.message.to_string().contains(name),
            "{name}: {}",
            e.message
        );
        assert!(f.log().is_empty(), "{name}: {:?}", f.log());
    }
    // a partial read, by its record or its name
    let dir = backup_dir("restore-partial");
    let file = restore_pair(&dir, info.clone(), &data, |r| {
        r.stopped = Some((0x0800_4000, "no reply".into()));
    });
    let e = crate::restore::load(&file).unwrap_err();
    assert!(
        e.message.to_string().contains("partial read"),
        "{}",
        e.message
    );
    let p = dir.join("mcu.partial.bin");
    std::fs::rename(&file, &p).unwrap();
    let e = crate::restore::load(&p).unwrap_err();
    assert!(
        e.message.to_string().contains("partial backup"),
        "{}",
        e.message
    );
    // either file of the pair names it
    let dir = backup_dir("restore-either");
    let file = restore_pair(&dir, info, &data, |_| {});
    let a = crate::restore::load(&file).unwrap();
    let b = crate::restore::load(&dir.join("mcu.backup.kdl")).unwrap();
    assert_eq!(a, b);
}

/// A board that is not the record's is refused before any block is
/// written: another chip, application start or link before anything is
/// touched; another chip id before the reset; another Katapult (serial
/// number, block size) after CONNECT, with COMPLETE and no SEND_BLOCK.
#[test]
fn a_mismatched_identity_is_refused_before_any_write() {
    let data = klipper_image();
    type Tweak = fn(&mut crate::backup::BackupRecord);
    let before: [(&str, Tweak); 4] = [
        ("another chip family", |r| {
            r.chip = "STM32H723ZG".into();
            r.family = "stm32h723".into();
            r.katapult.mcu = "stm32h723xx".into();
        }),
        ("application", |r| r.katapult.app_start = 0x0800_4000),
        ("over CAN", |r| {
            r.link = crate::backup::LinkRec::Can {
                interface: "can0".into(),
                katapult_uuid: "0a1b2c3d4e5f".into(),
            };
        }),
        ("chip id's hash", |r| r.uid_hash = Some(2)),
    ];
    for (want, tweak) in before {
        let dir = backup_dir(&format!("restore-id-{}", want.len()));
        let mut f = KFake::new();
        f.state = Ok(BoardState {
            uid_hash: Some(1),
            ..BoardState::default()
        });
        let file = restore_pair(&dir, f.dev().info.clone(), &data, tweak);
        let e = run_restore(&mut f, target(), &file, Request::default()).unwrap_err();
        assert_eq!(e.kind, ExitKind::Refused, "{want}");
        assert!(
            e.message.to_string().contains(want),
            "{want}: {}",
            e.message
        );
        assert!(!f.logged("enter") && !f.logged("touch"), "{want}");
        assert!(f.dev().commands.is_empty(), "{want}");
    }
    let after: [(&str, Tweak); 2] = [
        ("USB serial number is KATAPULT0123", |r| {
            if let crate::backup::LinkRec::Usb {
                katapult_serial, ..
            } = &mut r.link
            {
                *katapult_serial = Some("OTHER".into());
            }
        }),
        ("block size", |r| r.katapult.block_size = 128),
    ];
    for (want, tweak) in after {
        let dir = backup_dir(&format!("restore-after-{}", want.len()));
        let mut f = KFake::new();
        let file = restore_pair(&dir, f.dev().info.clone(), &data, tweak);
        let e = run_restore(&mut f, target(), &file, Request::default()).unwrap_err();
        assert_eq!(e.kind, ExitKind::Failed, "{want}");
        assert!(
            e.message.to_string().contains(want),
            "{want}: {}",
            e.message
        );
        let dev = f.dev();
        assert!(!dev.commands.contains(&0x12), "{want}: a block was written");
        assert!(dev.completed, "{want}");
    }
}

/// A block that reads back different: VERIFY FAILED, the board left in
/// Katapult without COMPLETE.
#[test]
fn a_read_back_that_differs_does_not_complete() {
    let dir = backup_dir("restore-verify");
    let mut f = KFake::new();
    f.s.borrow_mut().port.as_mut().unwrap().dev.wrong_read_back = Some(START + 64 * 40);
    let data = klipper_image();
    let file = restore_pair(&dir, f.dev().info.clone(), &data, |_| {});
    let e = run_restore(&mut f, target(), &file, Request::default()).unwrap_err();
    assert_eq!(e.kind, ExitKind::InBootloader);
    assert!(
        e.message.to_string().contains("VERIFY FAILED"),
        "{}",
        e.message
    );
    assert!(!f.dev().completed);
}

/// The recovery path: a board left waiting in Katapult is restored when
/// named by --port; its come-back looks for the recorded serial number.
#[test]
fn a_waiting_katapult_is_restored_by_port() {
    let dir = backup_dir("restore-waiting");
    let mut f = KFake::new();
    f.s.borrow_mut().phase = Phase::Boot;
    f.comes_back = false;
    f.other_back = true;
    let data = klipper_image();
    let file = restore_pair(&dir, f.dev().info.clone(), &data, |_| {});
    let r = Request {
        port: Some("/dev/ttyACM1".into()),
        yes: true,
        ..Request::default()
    };
    // the device that appears has another serial number: not the board
    let e = run_restore(&mut f, target(), &file, r.clone()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    let m = e.message.to_string();
    assert!(m.contains("recorded serial number KLIPPER1"), "{m}");
    assert!(
        m.contains("read back (its sha256 matched the record)"),
        "{m}"
    );
    assert_eq!(&f.dev().flash[..6144], data.as_slice());
    // with the serial number it is back
    let mut f = KFake::new();
    f.s.borrow_mut().phase = Phase::Boot;
    f.comes_back = false;
    f.other_back = true;
    f.back_serial = Some("KLIPPER1".into());
    let ok = run_restore(&mut f, target(), &file, r).unwrap();
    assert!(ok.contains("Restored"), "{ok}");
    assert!(ok.contains("does not answer Klipper's identify"), "{ok}");
}

/// `--dry-run` names the file, the checks and what is written.
#[test]
fn the_restore_plan_names_the_file_and_the_checks() {
    let dir = backup_dir("restore-plan");
    let data = klipper_image();
    let file = restore_pair(&dir, SimKatapult::skr(&[]).info, &data, |_| {});
    let spec = crate::restore::load(&file).unwrap();
    let p = plan(
        target(),
        Request {
            restore: Some(spec),
            ..Request::default()
        },
    )
    .unwrap();
    let d = p.describe();
    for want in [
        "restore plan for mcu",
        "mcu.bin",
        "6144 bytes",
        "Klipper v0.13.0",
        "USB serial number KLIPPER1",
        "Katapult's USB serial number KATAPULT0123",
        "all-0xFF ones too",
        "nothing is touched",
    ] {
        assert!(d.contains(want), "{want}: {d}");
    }
}

/// A whole printer's backup and restore check every device with the real
/// steps: a device not flashed through Katapult (an RP2040 Eddy with
/// `bootloader "none"`), last in the order, is refused by the check, before
/// the first device is reset or read (review finding 1).
#[test]
fn a_device_without_katapult_is_refused_before_any_is_touched() {
    kiseki_link::owner::private_lock_dir_for_tests();
    let eddy = |r: Request| {
        let mut t = target();
        t.device = Some("eddy".into());
        t.id = Some("e".into());
        t.bootloader = "none".into();
        let p = plan(t, r).unwrap();
        assert_ne!(p.method, Method::Katapult);
        p
    };
    // backup
    let dir = backup_dir("every-nokat");
    let mut f = KFake::new();
    let main = plan(
        target(),
        Request {
            yes: true,
            ..backup_req(&dir)
        },
    )
    .unwrap();
    let other = eddy(Request {
        yes: true,
        ..crate::backup::test_request(&dir, "eddy")
    });
    let e = crate::backup_every(&[main, other], &mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    let m = e.message.to_string();
    assert!(
        m.contains("eddy: a backup reads the board through Katapult"),
        "{m}"
    );
    assert!(m.contains("not read: mcu, eddy"), "{m}");
    assert!(!f.logged("enter") && !f.logged("touch"), "{:?}", f.log());
    assert!(f.dev().commands.is_empty());
    assert!(!dir.join("mcu.bin").exists() && !dir.join("mcu.partial.bin").exists());
    // restore
    let dir = backup_dir("every-nokat-restore");
    let mut f = KFake::new();
    let file = restore_pair(&dir, f.dev().info.clone(), &klipper_image(), |_| {});
    let spec = crate::restore::load(&file).unwrap();
    let main = plan(
        target(),
        Request {
            yes: true,
            restore: Some(spec.clone()),
            ..Request::default()
        },
    )
    .unwrap();
    let mut s2 = spec;
    s2.record.device = Some("eddy".into());
    let other = eddy(Request {
        yes: true,
        restore: Some(s2),
        ..Request::default()
    });
    let e = crate::restore_every(&[main, other], &[], &mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    let m = e.message.to_string();
    assert!(m.contains("eddy: a restore writes through Katapult"), "{m}");
    assert!(!f.logged("enter") && !f.logged("touch"), "{:?}", f.log());
    assert!(f.dev().commands.is_empty());
}

/// The record with nothing to compare the identity by (USB, no serial
/// numbers, no chip id's hash).
fn no_identity(r: &mut crate::backup::BackupRecord) {
    r.link = crate::backup::LinkRec::Usb {
        usb_path: Some("1-1.3".into()),
        usb_id: Some("1d50:614e".into()),
        serial: None,
        katapult_serial: None,
    };
    r.uid_hash = None;
}

/// A record of another board id and device whose identity cannot be
/// compared at all is refused before anything is touched, naming both, as
/// Klipper and as Kiseki (review finding 2).
#[test]
fn another_board_without_identity_is_refused_before_anything() {
    for kiseki in [false, true] {
        let dir = backup_dir(&format!("restore-other-board-{kiseki}"));
        let mut f = KFake::new();
        let file = restore_pair(&dir, f.dev().info.clone(), &klipper_image(), |r| {
            no_identity(r);
            r.board = "some-other-g0b1-board".into();
            r.device = Some("toolhead".into());
            if kiseki {
                r.ran = crate::backup::Ran::Kiseki {
                    device_id: "toolhead".into(),
                    build_hash: 7,
                    image_id: kiseki_proto::ImageId::NONE,
                };
            }
        });
        let r = Request {
            yes: true,
            accept_unknown_state: true,
            ..Request::default()
        };
        let e = run_restore(&mut f, target(), &file, r).unwrap_err();
        assert_eq!(e.kind, ExitKind::Refused, "kiseki={kiseki}");
        assert_eq!(e.nothing, Some(crate::NOTHING_TOUCHED));
        let m = e.message.to_string();
        assert!(
            m.contains("board some-other-g0b1-board, this is board btt-skr-mini-e3-v3.0"),
            "{m}"
        );
        assert!(m.contains("device `toolhead`, this is device `mcu`"), "{m}");
        assert!(m.contains("cannot be checked"), "{m}");
        assert!(!f.logged("enter") && !f.logged("touch"), "{:?}", f.log());
        assert!(f.dev().commands.is_empty());
    }
}

/// The same board id and device, nothing to compare: asked on a terminal,
/// `--yes --accept-unknown-state` without one; `--yes` alone answers
/// nothing, and the plan says the identity is not checked.
#[test]
fn a_restore_without_identity_is_asked() {
    let data = klipper_image();
    let pair = |name: &str, f: &KFake| {
        let dir = backup_dir(name);
        restore_pair(&dir, f.dev().info.clone(), &data, no_identity)
    };
    // no terminal, --yes alone: refused before anything
    let mut f = KFake::new();
    let file = pair("restore-noid-yes", &f);
    let r = Request {
        yes: true,
        ..Request::default()
    };
    let e = run_restore(&mut f, target(), &file, r).unwrap_err();
    assert_eq!(e.nothing, Some(crate::NOTHING_TOUCHED));
    let m = e.message.to_string();
    assert!(m.contains("identity not checked"), "{m}");
    assert!(m.contains("--yes --accept-unknown-state"), "{m}");
    assert!(f.dev().commands.is_empty());
    // a terminal that says no: asked, nothing touched
    let mut f = KFake::new();
    let file = pair("restore-noid-no", &f);
    f.interactive = true;
    f.answer = false;
    let e = run_restore(&mut f, target(), &file, Request::default()).unwrap_err();
    assert!(e.message.to_string().contains("not confirmed"), "{e}");
    assert!(f.said("is not checked against"), "{:?}", f.log());
    assert!(f.logged("ask Continue?"));
    assert!(!f.logged("enter") && f.dev().commands.is_empty());
    // --yes --accept-unknown-state: written
    let mut f = KFake::new();
    let file = pair("restore-noid-accept", &f);
    f.comes_back = false;
    f.other_back = true;
    let r = Request {
        yes: true,
        accept_unknown_state: true,
        ..Request::default()
    };
    run_restore(&mut f, target(), &file, r).unwrap();
    assert!(f.said("is not checked against"));
    assert!(f.dev().commands.contains(&0x12));
    // the plan says so
    let spec = crate::restore::load(&file).unwrap();
    let p = plan(
        target(),
        Request {
            restore: Some(spec),
            ..Request::default()
        },
    )
    .unwrap();
    assert!(
        p.describe().contains("identity      NOT checked"),
        "{}",
        p.describe()
    );
}

/// A record of another board id that holds a chip id's hash only, of a
/// board that shows none now: nothing matched, so it is not written
/// (COMPLETE, no block); with Katapult's serial number matching it is
/// written, after the notice.
#[test]
fn another_board_is_written_only_when_something_matched() {
    let data = klipper_image();
    let dir = backup_dir("restore-other-nomatch");
    let mut f = KFake::new();
    let file = restore_pair(&dir, f.dev().info.clone(), &data, |r| {
        no_identity(r);
        r.uid_hash = Some(5);
        r.board = "some-other-g0b1-board".into();
    });
    let e = run_restore(&mut f, target(), &file, Request::default()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    let m = e.message.to_string();
    assert!(m.contains("matched its record"), "{m}");
    let dev = f.dev();
    assert!(!dev.commands.contains(&0x12) && dev.completed);
    // the same board id, nothing matched: the question, here refused
    // without a terminal (COMPLETE, nothing written)
    let dir = backup_dir("restore-same-nomatch");
    let mut f = KFake::new();
    let file = restore_pair(&dir, f.dev().info.clone(), &data, |r| {
        no_identity(r);
        r.uid_hash = Some(5);
    });
    let e = run_restore(&mut f, target(), &file, Request::default()).unwrap_err();
    assert!(
        e.message.to_string().contains("identity not checked"),
        "{e}"
    );
    let dev = f.dev();
    assert!(!dev.commands.contains(&0x12) && dev.completed);
    // Katapult's serial number matches: written
    let dir = backup_dir("restore-other-match");
    let mut f = KFake::new();
    f.comes_back = false;
    f.other_back = true;
    let file = restore_pair(&dir, f.dev().info.clone(), &data, |r| {
        no_identity(r);
        if let crate::backup::LinkRec::Usb {
            katapult_serial, ..
        } = &mut r.link
        {
            *katapult_serial = Some("KATAPULT0123".into());
        }
        r.board = "some-other-g0b1-board".into();
    });
    run_restore(&mut f, target(), &file, Request::default()).unwrap();
    assert!(f.said("read from board some-other-g0b1-board"));
    assert!(f.dev().commands.contains(&0x12));
}

/// A whole printer's restore that fails on the board names how to restore
/// that device alone, with its file (review note 9).
#[test]
fn a_failed_restore_of_every_device_names_the_one_board_command() {
    kiseki_link::owner::private_lock_dir_for_tests();
    let dir = backup_dir("restore-every-verify");
    let mut f = KFake::new();
    f.s.borrow_mut().port.as_mut().unwrap().dev.wrong_read_back = Some(START + 64 * 40);
    let file = restore_pair(&dir, f.dev().info.clone(), &klipper_image(), |_| {});
    let mut p = plan(
        target(),
        Request {
            yes: true,
            restore: Some(crate::restore::load(&file).unwrap()),
            ..Request::default()
        },
    )
    .unwrap();
    p.timeouts.bootloader = Duration::from_secs(3);
    let e = crate::restore_every(&[p], &[], &mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::InBootloader);
    let m = e.message.to_string();
    assert!(m.contains("VERIFY FAILED"), "{m}");
    assert!(
        m.contains(&format!("--device mcu {}", file.display())),
        "{m}"
    );
}
