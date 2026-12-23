// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `katapult` method on a UART link against a fake machine in virtual
//! time: one serial port on which the board answers as its Kiseki image,
//! or, after the bootloader request, as a simulated Katapult (only at the
//! baud rate Katapult was built for), and after COMPLETE as the image
//! written.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use crate::env::{BoardState, EnterError, Env, ExtCommand, Session};
use crate::katapult::client::{Port, SendError};
use crate::katapult::proto::ConnectInfo;
use crate::katapult::sim::{SimKatapult, SimPort};
use kiseki_proto::identity::Identity;
use kiseki_proto::{BootloaderKind, DeviceId, FirmwareVersion, PROTOCOL_VERSION, SCHEMA_HASH};
use kiseki_time::{Clock, World};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

const HASH: u64 = 0x015c_0944_9abc_def0;
const OLD: u64 = 0x015c_0944_0000_0077;
const START: u32 = 0x0800_4000;
const TTY: &str = "/dev/ttyS1";

fn image() -> Vec<u8> {
    (0..3000u32).map(|i| (i * 7 % 253) as u8).collect()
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

/// The SV06 ACE main board's Katapult as assumed: built for the STM32F407
/// the GD32F425 clones, application at 16 KiB.
fn sv06_katapult() -> SimKatapult {
    SimKatapult::new(
        ConnectInfo {
            protocol: 0x0001_0000,
            app_start: START,
            block_size: 64,
            mcu: "stm32f407xx".into(),
            version: "sim".into(),
        },
        496 * 1024,
        2048,
        &[0x22; 4096],
    )
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    /// The old Kiseki image runs.
    App,
    /// Katapult waits.
    Boot,
    /// The image written runs.
    New,
    /// Another firmware runs (answers neither).
    Other,
    /// Klipper runs (answers only Klipper's identify, at its rate).
    Klipper,
}

struct Shared {
    phase: Phase,
    log: Vec<String>,
    port: Option<SimPort>,
    interrupted: bool,
    /// The port is open (an exclusive open each).
    open: bool,
    /// After COMPLETE the board runs Klipper again (a restore of it).
    klipper_back: Option<crate::klipper_sim::Shared>,
}

type S = Rc<RefCell<Shared>>;

struct UFake {
    clock: Clock,
    s: S,
    state: Result<BoardState, String>,
    schema: u64,
    entry: Result<BootloaderKind, EnterError>,
    /// The rate Katapult runs its UART at.
    katapult_baud: u32,
    /// The rate the Kiseki images (old and new) run their UART at.
    app_baud: u32,
    /// The id the running image answers with.
    app_id: String,
    back_id: String,
    back_hash: u64,
    /// The image written starts after COMPLETE.
    comes_back: bool,
    interactive: bool,
    answer: bool,
    /// Every open fails with this.
    open_error: Option<String>,
    /// Another Kiseki process holds the port's lock (a running daemon).
    port_owner: Option<String>,
    image_elf: Vec<u8>,
    /// The board as Klipper (used in [`Phase::Klipper`]).
    klipper: crate::klipper_sim::Shared,
    /// The rate Klipper runs its UART at.
    klipper_baud: u32,
    /// Katapult is installed: Klipper's request reaches it.
    has_katapult: bool,
    /// Everything sent on a port opened for Klipper.
    klipper_sent: Rc<RefCell<Vec<u8>>>,
    /// Once Klipper's bootloader request arrived, every open fails (a
    /// Klipper host reconnecting, or another program taking the port).
    taken_after_request: bool,
}

impl UFake {
    fn new() -> Self {
        let clock = World::new(7);
        UFake {
            clock: clock.clone(),
            s: Rc::new(RefCell::new(Shared {
                phase: Phase::App,
                log: Vec::new(),
                port: Some(SimPort::new(sv06_katapult(), clock)),
                interrupted: false,
                open: false,
                klipper_back: None,
            })),
            state: Ok(BoardState::default()),
            schema: SCHEMA_HASH,
            entry: Ok(BootloaderKind::Katapult),
            katapult_baud: 250_000,
            app_baud: 250_000,
            app_id: "sv06-main".into(),
            back_id: "sv06-main".into(),
            back_hash: HASH,
            comes_back: true,
            interactive: false,
            answer: true,
            open_error: None,
            port_owner: None,
            image_elf: crate::image::tests::elf(&[(START, &image())]),
            klipper: crate::klipper_sim::KlipperBoard::new(
                crate::klipper_sim::uart_dict(Some("Klipper"), "stm32f407xx", 250_000),
                5,
            ),
            klipper_baud: 250_000,
            has_katapult: true,
            klipper_sent: Rc::default(),
            taken_after_request: false,
        }
    }
    fn log(&self) -> Vec<String> {
        self.s.borrow().log.clone()
    }
    fn logged(&self, p: &str) -> bool {
        self.log().iter().any(|l| l.starts_with(p))
    }
    fn dev(&self) -> SimKatapult {
        self.s.borrow().port.as_ref().unwrap().dev.clone()
    }
    fn take_open(&self, what: String) -> Result<(), String> {
        let mut s = self.s.borrow_mut();
        s.log.push(what);
        if let Some(e) = &self.open_error {
            return Err(format!("{TTY}: {e}"));
        }
        if self.taken_after_request && self.klipper.borrow().rebooted {
            return Err(format!("{TTY}: Device or resource busy"));
        }
        if s.open {
            return Err(format!("{TTY}: Device or resource busy (opened twice)"));
        }
        s.open = true;
        Ok(())
    }
}

struct FSession {
    s: S,
    phase: Phase,
    ident: Identity,
    state: Result<BoardState, String>,
    entry: Result<BootloaderKind, EnterError>,
    /// The port was opened at the image's rate.
    at_rate: bool,
}

impl Session for FSession {
    fn identify(&mut self) -> Result<Identity, String> {
        self.s.borrow_mut().log.push("identify".into());
        if !self.at_rate {
            return Err("no reply (another baud rate)".into());
        }
        match self.phase {
            Phase::App | Phase::New => Ok(self.ident),
            Phase::Boot | Phase::Other | Phase::Klipper => Err("no reply".into()),
        }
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

impl Drop for FSession {
    fn drop(&mut self) {
        self.s.borrow_mut().open = false;
    }
}

/// The port opened raw: Katapult when it waits there at this baud rate,
/// silence otherwise (a Kiseki image or another firmware drops the bytes).
struct FPort {
    s: S,
    clock: Clock,
    /// Katapult answers on it.
    katapult: bool,
    /// Klipper reads it (at its rate): Katapult's CONNECT probe reaches it.
    klipper: Option<crate::klipper_sim::Shared>,
}

impl Port for FPort {
    fn send(&mut self, b: &[u8], wait: Duration) -> Result<(), SendError> {
        if let Some(k) = &self.klipper
            && self.s.borrow().phase == Phase::Klipper
        {
            k.borrow_mut().receive(b);
        }
        let mut s = self.s.borrow_mut();
        if !(self.katapult && s.phase == Phase::Boot) {
            return Ok(());
        }
        let p = s.port.as_mut().unwrap();
        p.send(b, wait)?;
        if p.dev.completed {
            s.phase = Phase::New;
            if let Some(k) = &s.klipper_back {
                k.borrow_mut().rebooted = false;
                s.phase = Phase::Klipper;
            }
        }
        Ok(())
    }
    fn recv(&mut self, buf: &mut [u8], wait: Duration) -> Result<usize, String> {
        let live = self.katapult && matches!(self.s.borrow().phase, Phase::Boot | Phase::New);
        if !live {
            self.clock.sleep(wait);
            return Ok(0);
        }
        // The simulated port sleeps in virtual time itself.
        let mut port = self.s.borrow_mut().port.take().unwrap();
        let r = port.recv(buf, wait);
        self.s.borrow_mut().port = Some(port);
        r
    }
}

impl Drop for FPort {
    fn drop(&mut self) {
        let mut s = self.s.borrow_mut();
        s.log.push("close raw".into());
        s.open = false;
    }
}

/// The port opened for Klipper: the simulated Klipper board while Klipper
/// runs at this rate, silence otherwise. Klipper's bootloader request
/// turns the board into Katapult (or, without Katapult, silence).
struct KPort {
    s: S,
    inner: crate::klipper_sim::KlipperPort,
    at_rate: bool,
    has_katapult: bool,
}

impl KPort {
    fn live(&self) -> bool {
        self.at_rate && self.s.borrow().phase == Phase::Klipper
    }
}

impl Port for KPort {
    fn send(&mut self, b: &[u8], wait: Duration) -> Result<(), SendError> {
        self.inner.sent.borrow_mut().extend_from_slice(b);
        if self.live() {
            self.inner.board.borrow_mut().receive(b);
            if self.inner.board.borrow().rebooted {
                let mut s = self.s.borrow_mut();
                s.log.push("klipper rebooted".into());
                s.phase = if self.has_katapult {
                    Phase::Boot
                } else {
                    Phase::Other
                };
            }
        }
        let _ = wait;
        Ok(())
    }
    fn recv(&mut self, buf: &mut [u8], wait: Duration) -> Result<usize, String> {
        if self.live() {
            return self.inner.recv(buf, wait);
        }
        self.inner.clock.sleep(wait);
        Ok(0)
    }
}

impl Drop for KPort {
    fn drop(&mut self) {
        let mut s = self.s.borrow_mut();
        s.log.push("close klipper".into());
        s.open = false;
    }
}

impl Env for UFake {
    fn clock(&self) -> Clock {
        self.clock.clone()
    }
    fn usb_devices(&self) -> Vec<(String, PathBuf)> {
        Vec::new()
    }
    fn usb_path(&self, _path: &Path) -> Option<String> {
        None
    }
    fn open(&mut self, path: &str) -> Result<Box<dyn Session>, String> {
        panic!("a UART is opened at its baud rate, not by open({path})")
    }
    fn open_uart(&mut self, path: &str, baud: u32) -> Result<Box<dyn Session>, String> {
        assert_eq!(path, TTY);
        self.take_open(format!("open {path} {baud}"))?;
        let phase = self.s.borrow().phase;
        let ident = match phase {
            Phase::New if self.comes_back => ident(&self.back_id, self.back_hash, SCHEMA_HASH),
            Phase::New => ident("x", 0, 0),
            _ => ident(&self.app_id, OLD, self.schema),
        };
        let phase = match phase {
            Phase::New if !self.comes_back => Phase::Other,
            p => p,
        };
        Ok(Box::new(FSession {
            s: self.s.clone(),
            phase,
            ident,
            state: self.state.clone(),
            entry: self.entry.clone(),
            at_rate: baud == self.app_baud,
        }))
    }
    fn open_katapult_uart(&mut self, path: &str, baud: u32) -> Result<Box<dyn Port>, String> {
        assert_eq!(path, TTY);
        self.take_open(format!("open raw {path} {baud}"))?;
        Ok(Box::new(FPort {
            s: self.s.clone(),
            clock: self.clock.clone(),
            katapult: baud == self.katapult_baud,
            klipper: (baud == self.klipper_baud).then(|| self.klipper.clone()),
        }))
    }
    fn open_klipper(&mut self, path: &str, baud: u32) -> Result<Box<dyn Port>, String> {
        assert_eq!(path, TTY);
        self.take_open(format!("open klipper {path} {baud}"))?;
        Ok(Box::new(KPort {
            s: self.s.clone(),
            inner: crate::klipper_sim::KlipperPort {
                board: self.klipper.clone(),
                clock: self.clock.clone(),
                sent: self.klipper_sent.clone(),
            },
            at_rate: baud == self.klipper_baud,
            has_katapult: self.has_katapult,
        }))
    }
    fn rom_loaders(&self) -> Vec<String> {
        if self.klipper.borrow().rebooted && !self.has_katapult {
            vec!["0483:df11 STM32 ROM USB DFU on 1-1.4".into()]
        } else {
            Vec::new()
        }
    }
    fn claim_port(
        &mut self,
        path: &str,
    ) -> Result<Vec<kiseki_link::owner::Ownership>, kiseki_link::owner::OwnershipError> {
        self.s.borrow_mut().log.push(format!("claim {path}"));
        match &self.port_owner {
            Some(o) => Err(kiseki_link::owner::OwnershipError::InUse {
                device: path.into(),
                owner: Some(o.clone()),
                lock: PathBuf::from("/run/kiseki/serial.lock"),
            }),
            None => Ok(Vec::new()),
        }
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
    fn touch_1200(&mut self, path: &str) -> Result<Option<String>, String> {
        panic!("no 1200-baud touch on a UART ({path})")
    }
    fn read_image(&self, _elf: &Path) -> Result<Vec<u8>, String> {
        Ok(self.image_elf.clone())
    }
    fn hold_interrupts(&mut self, on: bool) {
        self.s.borrow_mut().log.push(format!("hold {on}"));
    }
}

impl kiseki_term::Term for UFake {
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
        device: Some("main".into()),
        id: Some("sv06-main".into()),
        previous_id: None,
        chip_suffix: false,
        config_path: Some(TTY.into()),
        link: LinkClass::Uart,
        board: "sovol-sv06-ace-main".into(),
        chip: "GD32F425RE".into(),
        rp2040: false,
        bootloader: "katapult".into(),
        elf: PathBuf::from("/fw/kiseki-fw-stm32"),
        build_hash: HASH,
        can_interface: None,
        can_bitrate: None,
        uart_baud: Some(250_000),
        katapult_baud: None,
        prebuilt: false,
        bridge: None,
        app_start: START,
        flash_end: 0x0808_0000,
    }
}

fn plan_of(t: Target, r: Request) -> FlashPlan {
    let mut p = plan(t, r).unwrap();
    p.timeouts.come_back = Duration::from_secs(2);
    p.timeouts.bootloader = Duration::from_secs(3);
    p
}

fn run_target(f: &mut UFake, t: Target, r: Request) -> Result<String, Failure> {
    kiseki_link::owner::private_lock_dir_for_tests();
    flash(&plan_of(t, r), f)
}

fn run_with(f: &mut UFake, r: Request) -> Result<String, Failure> {
    run_target(f, target(), r)
}

fn run(f: &mut UFake) -> Result<String, Failure> {
    run_with(f, Request::default())
}

#[test]
fn katapult_is_chosen_on_a_uart_link() {
    let p = plan(target(), Request::default()).unwrap();
    assert_eq!(p.method, Method::Katapult);
    assert_eq!(p.why, "bootloader katapult, UART link");
    assert_eq!(p.finding, Finding::Port(TTY.into()));
    // --port names another port than the config's.
    let p = plan(
        target(),
        Request {
            port: Some("/dev/ttyAMA0".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(p.finding, Finding::Port("/dev/ttyAMA0".into()));
}

#[test]
fn a_uart_without_a_port_and_probe_flags_are_refused() {
    let mut t = target();
    t.config_path = None;
    let e = plan(t, Request::default()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.to_string().contains("no serial port"), "{e}");
    for r in [
        Request {
            dead_board: true,
            ..Default::default()
        },
        Request {
            probe: Some("0483:3748".into()),
            ..Default::default()
        },
        Request {
            usb_path: Some("1-1".into()),
            ..Default::default()
        },
        Request {
            katapult_uuid: Some([1; 6]),
            ..Default::default()
        },
    ] {
        assert_eq!(
            plan(target(), r).unwrap_err().kind,
            ExitKind::Refused,
            "a flag of another method"
        );
    }
}

#[test]
fn the_dry_run_names_port_baud_and_the_same_rate_for_katapult() {
    let mut t = target();
    t.uart_baud = Some(115_200);
    let d = plan(t, Request::default()).unwrap().describe();
    assert!(
        d.contains("katapult over UART (bootloader katapult, UART link)"),
        "{d}"
    );
    assert!(d.contains("/dev/ttyS1 at 115200 baud"), "{d}");
    assert!(
        d.contains(
            "Katapult runs the same rate, the board file's bootloader \"katapult\" names no baud="
        ),
        "{d}"
    );
    assert!(d.contains("CONNECT on /dev/ttyS1 at 115200 baud"), "{d}");
    assert!(d.contains("serial port /dev/ttyS1"), "{d}");
    assert!(d.contains("no 1200-baud touch"), "{d}");
    assert!(d.contains("nothing is touched by --dry-run"), "{d}");
}

#[test]
fn flashes_through_the_running_image_and_comes_back_on_the_same_port() {
    let mut f = UFake::new();
    let ok = run(&mut f).unwrap();
    assert!(ok.contains("ready as 'sv06-main'"), "{ok}");
    let dev = f.dev();
    assert_eq!(dev.image(3000), image().as_slice());
    assert!(dev.completed);
    let log = f.log();
    let pos = |p: &str| log.iter().position(|l| l.starts_with(p)).unwrap();
    // Katapult first (silent: the image runs), then the image, then the
    // request, then Katapult on the same port, then Identify of the new
    // image; every open at the link's baud rate.
    assert_eq!(log[0], "claim /dev/ttyS1");
    assert_eq!(
        log.iter().find(|l| l.starts_with("open")).unwrap(),
        "open raw /dev/ttyS1 250000"
    );
    assert!(pos("close raw") < pos("open /dev/ttyS1 250000"));
    assert!(pos("identify") < pos("state"));
    assert!(pos("state") < pos("enter"));
    let second_raw = log
        .iter()
        .enumerate()
        .filter(|(_, l)| l.starts_with("open raw"))
        .nth(1)
        .unwrap()
        .0;
    assert!(pos("enter") < second_raw);
    assert!(f.logged("say Katapult on /dev/ttyS1"));
    assert!(f.logged("say Katapult reports: MCU `stm32f407xx`"));
    assert!(log.contains(&"hold false".to_string()));
    assert!(
        log.iter()
            .all(|l| !l.starts_with("open") || l.ends_with(" 250000"))
    );
}

#[test]
fn another_baud_rate_is_used_everywhere() {
    let mut f = UFake::new();
    f.katapult_baud = 115_200;
    f.app_baud = 115_200;
    let mut t = target();
    t.uart_baud = Some(115_200);
    run_target(&mut f, t, Request::default()).unwrap();
    assert!(
        f.log()
            .iter()
            .all(|l| !l.starts_with("open") || l.ends_with(" 115200"))
    );
}

/// Katapult built for another rate than the link's: it is not found after
/// the reset, nothing is written, and the message names the rate.
#[test]
fn katapult_at_another_baud_rate_is_reported_not_written() {
    let mut f = UFake::new();
    f.katapult_baud = 115_200;
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    let m = e.message.to_string();
    assert!(
        m.contains("Katapult did not answer on /dev/ttyS1 at 250000 baud"),
        "{m}"
    );
    assert!(
        m.contains("another rate than 250000 baud (the link's `baud=`"),
        "{m}"
    );
    assert!(
        m.contains("`bootloader \"katapult\" offset=... baud=<rate>`"),
        "{m}"
    );
    assert!(m.contains("nothing was written"), "{m}");
    assert!(f.dev().commands.is_empty());
}

/// The SV06 ACE main board as the owner runs it: the link at 1 500 000
/// baud, Katapult as built at 250 000 (the board file's
/// `bootloader "katapult" baud=`).
fn fast_link() -> (UFake, Target) {
    let mut f = UFake::new();
    f.app_baud = 1_500_000;
    let mut t = target();
    t.uart_baud = Some(1_500_000);
    t.katapult_baud = Some(250_000);
    (f, t)
}

#[test]
fn a_fast_link_with_katapult_at_its_own_rate_flashes_end_to_end() {
    let (mut f, t) = fast_link();
    let ok = run_target(&mut f, t, Request::default()).unwrap();
    assert!(ok.contains("ready as 'sv06-main'"), "{ok}");
    assert_eq!(f.dev().image(3000), image().as_slice());
    assert!(f.dev().completed);
    let log = f.log();
    let opens: Vec<&String> = log.iter().filter(|l| l.starts_with("open")).collect();
    // Probe for Katapult at its rate, Identify/state/enter at the link's,
    // Katapult at its rate again, come-back at the link's.
    assert_eq!(
        opens,
        [
            "open raw /dev/ttyS1 250000",
            "open /dev/ttyS1 1500000",
            "open raw /dev/ttyS1 250000",
            "open /dev/ttyS1 1500000",
        ],
        "{log:?}"
    );
    assert!(f.logged("say Katapult on /dev/ttyS1"));
}

#[test]
fn the_dry_run_names_both_rates() {
    let (_, t) = fast_link();
    let d = plan(t, Request::default()).unwrap().describe();
    assert!(
        d.contains(
            "/dev/ttyS1 at 1500000 baud (the link's baud=); Katapult at 250000 baud (the board file's bootloader \"katapult\" baud=)"
        ),
        "{d}"
    );
    assert!(
        d.contains("CONNECT on /dev/ttyS1 at 250000 baud: a Katapult"),
        "{d}"
    );
    assert!(
        d.contains("Identify of the Kiseki image at 1500000 baud"),
        "{d}"
    );
    assert!(
        d.contains("wait          CONNECT on /dev/ttyS1 at 250000 baud"),
        "{d}"
    );
    assert!(
        d.contains("come back     Identify on /dev/ttyS1 at 1500000 baud"),
        "{d}"
    );
}

#[test]
fn a_waiting_katapult_is_found_at_its_own_rate() {
    let (mut f, t) = fast_link();
    f.s.borrow_mut().phase = Phase::Boot;
    let ok = run_target(
        &mut f,
        t,
        Request {
            port: Some(TTY.into()),
            yes: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(ok.contains("ready as 'sv06-main'"), "{ok}");
    assert_eq!(f.dev().image(3000), image().as_slice());
    assert!(!f.logged("enter") && !f.logged("state"));
    let log = f.log();
    let opens: Vec<&String> = log.iter().filter(|l| l.starts_with("open")).collect();
    assert_eq!(
        opens,
        ["open raw /dev/ttyS1 250000", "open /dev/ttyS1 1500000"],
        "{log:?}"
    );
}

/// The board file names a Katapult rate the installed Katapult was not
/// built for: Katapult is not found after the request, nothing is written,
/// and the message names the rate and where it comes from.
#[test]
fn a_mismatched_katapult_rate_is_reported_not_written() {
    let (mut f, mut t) = fast_link();
    t.katapult_baud = Some(115_200);
    let e = run_target(&mut f, t, Request::default()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    let m = e.message.to_string();
    assert!(
        m.contains("Katapult did not answer on /dev/ttyS1 at 115200 baud"),
        "{m}"
    );
    assert!(
        m.contains(
            "another rate than 115200 baud (the board file's `bootloader \"katapult\" baud=`)"
        ),
        "{m}"
    );
    assert!(m.contains("nothing was written"), "{m}");
    assert!(f.logged("enter"));
    assert!(f.dev().commands.is_empty());
}

/// Neither answers at their rates: the refusal names both.
#[test]
fn neither_answering_names_both_rates() {
    let (mut f, t) = fast_link();
    f.app_baud = 250_000;
    let e = run_target(&mut f, t, Request::default()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    let m = e.message.to_string();
    assert!(
        m.contains(
            "answers neither Katapult's CONNECT at 250000 baud, nor Kiseki's Identify at 1500000 baud"
        ),
        "{m}"
    );
    assert!(
        m.contains(
            "runs the UART at 1500000 baud (the link's `baud=`) and Katapult at 250000 baud"
        ),
        "{m}"
    );
    assert!(
        m.contains(&format!(
            "`ks-device --serial {TTY} --baud <old rate> bootloader`, then this command with `--port {TTY} --yes`"
        )),
        "{m}"
    );
    assert!(f.dev().commands.is_empty());
}

/// A board already waiting in Katapult (an interrupted flash) is found by
/// CONNECT before anything Kiseki is sent, and written directly once its
/// unchecked identity is answered (--port with --yes).
#[test]
fn a_waiting_katapult_is_found_first_and_written() {
    let mut f = UFake::new();
    f.s.borrow_mut().phase = Phase::Boot;
    // Without a terminal and without --port --yes: refused, nothing written.
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message.to_string().contains("--port /dev/ttyS1 --yes"),
        "{e}"
    );
    assert!(!f.dev().commands.contains(&0x12));
    let ok = run_with(
        &mut f,
        Request {
            port: Some(TTY.into()),
            yes: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(ok.contains("ready as 'sv06-main'"), "{ok}");
    assert_eq!(f.dev().image(3000), image().as_slice());
    // Nothing Kiseki before the write: the only Identify is the come-back's.
    assert!(!f.logged("enter") && !f.logged("state"));
    assert_eq!(f.log().iter().filter(|l| *l == "identify").count(), 1);
    assert!(f.logged("say Found a waiting Katapult bootloader on /dev/ttyS1"));
}

#[test]
fn a_waiting_katapult_is_not_prechecked() {
    let mut f = UFake::new();
    f.s.borrow_mut().phase = Phase::Boot;
    kiseki_link::owner::private_lock_dir_for_tests();
    let e = precheck(&plan_of(target(), Request::default()), &mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.to_string().contains("waits in Katapult"), "{e}");
}

#[test]
fn the_precheck_reads_and_stops_before_the_request() {
    let mut f = UFake::new();
    kiseki_link::owner::private_lock_dir_for_tests();
    let ok = precheck(&plan_of(target(), Request::default()), &mut f).unwrap();
    assert!(ok.contains("checks passed"), "{ok}");
    assert!(f.logged("state") && !f.logged("enter"));
    assert!(f.dev().commands.is_empty());
}

/// Another firmware on the port (neither Katapult nor Kiseki answers): a
/// UART has no touch, so it is refused with nothing but the two requests.
#[test]
fn other_firmware_is_refused_without_a_touch() {
    let mut f = UFake::new();
    f.s.borrow_mut().phase = Phase::Other;
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    let m = e.message.to_string();
    assert!(
        m.contains("answers neither Katapult's CONNECT nor Kiseki's Identify"),
        "{m}"
    );
    assert!(m.contains("no 1200-baud touch"), "{m}");
    assert_eq!(e.nothing, Some(NOTHING_TOUCHED));
}

#[test]
fn another_device_on_the_port_is_refused() {
    let mut f = UFake::new();
    f.app_id = "toolhead".into();
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message.to_string().contains("is `toolhead`, not main"),
        "{e}"
    );
    assert!(!f.logged("enter"));
}

/// Drivers the stopped daemon left enabled (its session lasts until the
/// host-loss timeout on a UART): refused before the request, as on USB.
#[test]
fn enabled_drivers_and_motion_are_refused_before_the_request() {
    let mut f = UFake::new();
    f.state = Ok(BoardState {
        enabled: vec![0],
        ..Default::default()
    });
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.to_string().contains("host-loss timeout"), "{e}");
    assert!(!f.logged("enter"));
    let mut f = UFake::new();
    f.state = Ok(BoardState {
        moving: vec![1],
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
}

/// An image older than the bootloader request: no touch to fall back on.
#[test]
fn an_image_without_the_request_is_refused() {
    let mut f = UFake::new();
    f.schema = 0x1;
    f.entry = Err(EnterError::NotUnderstood("UnknownKey".into()));
    let e = run_with(
        &mut f,
        Request {
            accept_unknown_state: true,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert_eq!(e.nothing, Some(NOTHING_WRITTEN));
    assert!(e.message.to_string().contains("no 1200-baud touch"), "{e}");
}

/// The reply to the request is cut by the reset: Katapult is still found.
#[test]
fn a_lost_reply_to_the_request_still_finds_katapult() {
    let mut f = UFake::new();
    f.entry = Err(EnterError::NoReply("timeout".into()));
    run(&mut f).unwrap();
    assert!(f.logged("say No reply to the bootloader request"));
}

#[test]
fn a_held_port_is_refused_with_nothing_sent() {
    let mut f = UFake::new();
    f.open_error = Some("Device or resource busy".into());
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message
            .to_string()
            .contains("a Klipper host (or another program) holds /dev/ttyS1: stop it"),
        "{e}"
    );
    assert_eq!(e.nothing, Some(NOTHING_TOUCHED));
    assert!(f.dev().commands.is_empty());
    assert!(!f.logged("identify") && !f.logged("enter"));
}

/// A daemon that runs the device holds the port's lock: refused, naming
/// it, before the port is opened.
#[test]
fn a_daemon_holding_the_port_refuses_the_run() {
    let mut f = UFake::new();
    f.port_owner = Some("pid 4242, ks-printer".into());
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    let m = e.message.to_string();
    assert!(
        m.starts_with("main is owned by ks-printer (pid 4242)"),
        "{m}"
    );
    assert_eq!(f.log(), vec!["claim /dev/ttyS1".to_string()]);
}

fn prebuilt(hash: u64) -> (UFake, Target) {
    let mut f = UFake::new();
    f.image_elf = crate::image::tests::firmware_elf(START, &image(), hash);
    f.back_hash = hash;
    let t = Target {
        prebuilt: true,
        bridge: None,
        ..target()
    };
    (f, t)
}

/// `--elf` with this config's build: flashed as a fresh image.
#[test]
fn a_prebuilt_image_of_this_config_is_flashed() {
    let (mut f, t) = prebuilt(HASH);
    let ok = run_target(&mut f, t, Request::default()).unwrap();
    assert!(ok.contains("ready as 'sv06-main'"), "{ok}");
}

/// `--elf` built from another config (only the config hash differs, a
/// note on USB): its UART rate cannot be checked, so it is refused before
/// anything is sent; --force-firmware-change writes it after a warning.
#[test]
fn a_prebuilt_image_of_another_config_is_refused_on_a_uart() {
    let other = HASH ^ 0x1;
    assert_eq!(
        kiseki_board::build_word::difference(HASH, other),
        kiseki_board::build_word::Difference::Config
    );
    let (mut f, t) = prebuilt(other);
    let e = run_target(&mut f, t.clone(), Request::default()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    let m = e.message.to_string();
    assert!(m.contains("its rate cannot be checked"), "{m}");
    assert!(
        m.contains("--force-firmware-change if its link runs at 250000 baud"),
        "{m}"
    );
    assert!(f.log().is_empty(), "{:?}", f.log());
    assert!(f.dev().commands.is_empty());
    let (mut f, t) = prebuilt(other);
    run_target(
        &mut f,
        t,
        Request {
            force_firmware_change: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(
        f.log()
            .iter()
            .any(|l| l.contains("warning: on this UART link the image's rate is not checked")),
        "{:?}",
        f.log()
    );
}

#[test]
fn not_coming_back_is_a_failure_naming_the_port() {
    let mut f = UFake::new();
    f.comes_back = false;
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    let m = e.message.to_string();
    assert!(
        m.contains("did not answer Identify on /dev/ttyS1 at 250000 baud"),
        "{m}"
    );
}

#[test]
fn coming_back_with_another_build_hash_is_a_failure() {
    let mut f = UFake::new();
    f.back_hash = OLD;
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(
        e.message.to_string().contains("came back as `sv06-main`"),
        "{e}"
    );
}

/// Katapult built for the wrong chip on the port: refused after CONNECT,
/// COMPLETE sent, nothing written.
#[test]
fn a_katapult_for_another_chip_is_not_written() {
    let mut f = UFake::new();
    f.s.borrow_mut().port.as_mut().unwrap().dev.info.mcu = "stm32f446xx".into();
    let e = run(&mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(
        e.message.to_string().contains("refused before writing"),
        "{e}"
    );
    assert!(!f.dev().commands.contains(&0x12));
}

// ---------------------------------------------------------------- backup

fn run_backup(f: &mut UFake, r: Request) -> Result<String, Failure> {
    kiseki_link::owner::private_lock_dir_for_tests();
    crate::backup(&plan_of(target(), r), f)
}

fn assert_read_only_the_window(f: &UFake) {
    let dev = f.dev();
    assert!(!dev.commands.contains(&0x12), "a SEND_BLOCK was sent");
    assert!(!dev.commands.contains(&0x13), "an EOF was sent");
    assert_eq!(dev.read_addrs.len(), (0x0808_0000 - START) as usize / 64);
    assert!(
        dev.read_addrs
            .iter()
            .all(|&a| (START..0x0808_0000).contains(&a))
    );
    assert!(dev.completed);
}

/// A board running Kiseki on a UART: the bootloader request, the read, and
/// it answers Identify as the image it ran.
#[test]
fn backup_of_a_kiseki_uart_board() {
    let dir = crate::backup::test_dir("uart-kiseki");
    let mut f = UFake::new();
    f.back_hash = OLD;
    let ok = run_backup(&mut f, crate::backup::test_request(&dir, "main")).unwrap();
    assert!(ok.contains("ready as 'sv06-main'"), "{ok}");
    assert_read_only_the_window(&f);
    let bin = std::fs::read(dir.join("main.bin")).unwrap();
    assert_eq!(bin, vec![0x22; 4096]);
    let r = crate::backup::test_record(&dir.join("main.backup.kdl"));
    assert_eq!(r.sha256, crate::backup::sha256_hex(&bin));
    assert_eq!(
        r.link,
        crate::backup::LinkRec::Uart {
            path: TTY.into(),
            baud: 250_000
        }
    );
    assert_eq!(r.family, "gd32f425r");
}

/// A Katapult waiting on the UART: read directly, recorded as `unknown`;
/// afterwards only Katapult's silence is checked.
#[test]
fn backup_of_a_waiting_uart_katapult() {
    let dir = crate::backup::test_dir("uart-waiting");
    let mut f = UFake::new();
    f.s.borrow_mut().phase = Phase::Boot;
    let r = Request {
        port: Some(TTY.into()),
        yes: true,
        ..crate::backup::test_request(&dir, "main")
    };
    let ok = run_backup(&mut f, r).unwrap();
    assert!(ok.contains("only Katapult's absence is checked"), "{ok}");
    assert!(!f.logged("enter"));
    assert_read_only_the_window(&f);
    let r = crate::backup::test_record(&dir.join("main.backup.kdl"));
    assert!(
        matches!(r.ran, crate::backup::Ran::Unknown { .. }),
        "{:?}",
        r.ran
    );
}

/// S3: a board already waiting in Katapult on a UART, flashed with the
/// automatic backup: read into the pair before the first SEND_BLOCK.
#[test]
fn flash_backs_up_a_waiting_uart_katapult_first() {
    let dir = crate::backup::test_dir("uart-auto-waiting");
    let mut f = UFake::new();
    f.s.borrow_mut().phase = Phase::Boot;
    let r = Request {
        port: Some(TTY.into()),
        yes: true,
        auto_backup: crate::tests_katapult::auto_req(&dir).auto_backup,
        ..Request::default()
    };
    let r = run_with(&mut f, r);
    assert!(r.is_ok(), "{:?}", r.err().map(|e| e.message.to_string()));
    let dev = f.dev();
    let first_send = dev.commands.iter().position(|&k| k == 0x12).unwrap();
    assert!(
        dev.commands[..first_send]
            .iter()
            .filter(|&&k| k == 0x14)
            .count()
            > 1000
    );
    let rec = crate::backup::test_record(&dir.join("main-20261219T102231Z.backup.kdl"));
    assert!(
        matches!(rec.ran, crate::backup::Ran::Unknown { .. }),
        "{:?}",
        rec.ran
    );
    assert!(matches!(rec.link, crate::backup::LinkRec::Uart { .. }));
}

// --------------------------------------------- Klipper over the UART (S4)

/// A UART board running Klipper.
fn klipper_fake() -> UFake {
    let f = UFake::new();
    f.s.borrow_mut().phase = Phase::Klipper;
    f
}

/// The invariant: only `identify` reached the Klipper board, and nothing
/// shut it down.
fn assert_only_identify(f: &UFake) {
    let k = f.klipper.borrow();
    assert!(
        !k.shut_down,
        "the Klipper board was shut down: ids {:?}",
        k.ids
    );
    assert!(k.ids.iter().all(|&i| i == 1), "{:?}", k.ids);
}

fn klipper_req() -> Request {
    Request {
        yes: true,
        accept_unknown_state: true,
        ..Request::default()
    }
}

/// Identify (from a kept sequence other than 0, after the CONNECT probe's
/// bytes reached it), the checks, the request (`0x7E` and the 32-byte
/// string) at the link's rate, Katapult on the same port, the automatic
/// backup recorded as Klipper, the write, the come-back check.
#[test]
fn a_klipper_uart_board_is_rebooted_backed_up_and_flashed() {
    let dir = crate::backup::test_dir("uart-klipper");
    let mut f = klipper_fake();
    let r = Request {
        auto_backup: crate::tests_katapult::auto_req(&dir).auto_backup,
        ..klipper_req()
    };
    let ok = run_with(&mut f, r).unwrap();
    assert!(ok.contains("ready as 'sv06-main'"), "{ok}");
    assert_only_identify(&f);
    assert!(f.klipper.borrow().rebooted);
    let sent = f.klipper_sent.borrow().clone();
    let mut tail = vec![0x7E];
    tail.extend_from_slice(&crate::klipper::BOOTLOADER_REQUEST);
    assert!(sent.ends_with(&tail), "{sent:x?}");
    assert_eq!(f.dev().image(3000), image().as_slice());
    let log = f.log();
    let pos = |p: &str| log.iter().position(|l| l.contains(p)).unwrap();
    assert!(pos("open klipper /dev/ttyS1 250000") < pos("No Klipper host may run"));
    assert!(
        pos(
            "Katapult must be installed on it, its application starting at 0x08004000 and its UART at 250000 baud"
        ) < pos("klipper rebooted")
    );
    assert!(pos("reboots into its ROM loader") < pos("klipper rebooted"));
    assert!(pos("klipper rebooted") < pos("Katapult on /dev/ttyS1"));
    let rec = crate::backup::test_record(&dir.join("main-20261219T102231Z.backup.kdl"));
    assert_eq!(
        rec.ran,
        crate::backup::Ran::Klipper {
            evidence: "/dev/ttyS1 answers Klipper's identify at 250000 baud: app Klipper".into(),
            version: Some("v0.13.0-42-gabc".into()),
            mcu: Some("stm32f407xx".into()),
        }
    );
}

/// No terminal and not both flags: refused, nothing sent but identify; a
/// terminal is asked once, and "no" sends nothing.
#[test]
fn a_klipper_uart_board_needs_the_confirmation() {
    for r in [
        Request::default(),
        Request {
            yes: true,
            ..Request::default()
        },
        Request {
            accept_unknown_state: true,
            ..Request::default()
        },
    ] {
        let mut f = klipper_fake();
        let e = run_with(&mut f, r).unwrap_err();
        assert_eq!(e.kind, ExitKind::Refused, "{e}");
        assert!(
            e.message.to_string().contains("--accept-unknown-state"),
            "{e}"
        );
        assert!(
            e.message.to_string().contains("no Klipper host may run"),
            "{e}"
        );
        assert!(!f.klipper.borrow().rebooted);
        assert_only_identify(&f);
    }
    let mut f = klipper_fake();
    f.interactive = true;
    f.answer = false;
    let e = run_with(&mut f, Request::default()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert_eq!(f.log().iter().filter(|l| l.starts_with("ask")).count(), 1);
    assert!(!f.klipper.borrow().rebooted);
}

/// The dictionary's checks: another MCU, no `app`, another SERIAL_BAUD:
/// each refused with nothing sent but identify.
#[test]
fn a_klipper_uart_board_that_fails_a_check_is_refused() {
    for (dict, want) in [
        (
            crate::klipper_sim::uart_dict(Some("Klipper"), "stm32h723xx", 250_000),
            "reports MCU `stm32h723xx`",
        ),
        (
            crate::klipper_sim::uart_dict(None, "stm32f407xx", 250_000),
            "app (none)",
        ),
        (
            crate::klipper_sim::uart_dict(Some("Klipper"), "stm32f407xx", 115_200),
            "SERIAL_BAUD 115200",
        ),
    ] {
        let mut f = klipper_fake();
        f.klipper = crate::klipper_sim::KlipperBoard::new(dict, 0);
        let e = run_with(&mut f, klipper_req()).unwrap_err();
        assert_eq!(e.kind, ExitKind::Refused);
        assert!(e.message.to_string().contains(want), "{want}: {e}");
        assert!(!f.klipper.borrow().rebooted);
        assert_only_identify(&f);
        assert!(f.dev().commands.is_empty());
    }
}

/// Klipper at another rate than the link's: not found without
/// --klipper-baud (the refusal names it), found with it.
#[test]
fn klipper_baud_names_klippers_rate() {
    let mut f = klipper_fake();
    f.klipper_baud = 115_200;
    f.klipper = crate::klipper_sim::KlipperBoard::new(
        crate::klipper_sim::uart_dict(Some("Klipper"), "stm32f407xx", 115_200),
        0,
    );
    let e = run_with(&mut f, klipper_req()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    let m = e.message.to_string();
    assert!(
        m.contains("nor Klipper's identify at 250000 baud (--klipper-baud)"),
        "{m}"
    );
    let mut f = klipper_fake();
    f.klipper_baud = 115_200;
    f.klipper = crate::klipper_sim::KlipperBoard::new(
        crate::klipper_sim::uart_dict(Some("Klipper"), "stm32f407xx", 115_200),
        0,
    );
    let r = Request {
        klipper_baud: Some(115_200),
        ..klipper_req()
    };
    run_with(&mut f, r).unwrap();
    assert!(f.logged("open klipper /dev/ttyS1 115200"));
    // Katapult is reopened at its own rate
    let log = f.log();
    let rebooted = log.iter().position(|l| l == "klipper rebooted").unwrap();
    assert!(
        log[rebooted..]
            .iter()
            .any(|l| l == "open raw /dev/ttyS1 250000")
    );
    assert_only_identify(&f);
}

/// Without Katapult the board goes silent (its ROM loader): exit 1,
/// nothing written, the message says to switch it off and on and names the DFU
/// device seen on USB.
#[test]
fn a_klipper_uart_board_without_katapult_says_power_cycle_it() {
    let mut f = klipper_fake();
    f.has_katapult = false;
    let e = run_with(&mut f, klipper_req()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    let m = e.message.to_string();
    for want in [
        "Katapult did not answer on /dev/ttyS1 at 250000 baud",
        "nothing was written",
        "The board left Klipper",
        "ROM loader",
        "Switch the board off and on",
        "seen on USB: 0483:df11 STM32 ROM USB DFU on 1-1.4",
        "install Katapult",
    ] {
        assert!(m.contains(want), "{want}: {m}");
    }
    assert!(f.dev().commands.is_empty());
    assert_only_identify(&f);
}

/// The port cannot be opened again after Klipper's bootloader request:
/// the failure says to switch the board off and on (it may be in its ROM loader),
/// never that its old image is intact.
#[test]
fn a_klipper_uart_port_taken_after_the_request_says_power_cycle_it() {
    let mut f = klipper_fake();
    f.has_katapult = false;
    f.taken_after_request = true;
    let e = run_with(&mut f, klipper_req()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    let m = e.message.to_string();
    for want in [
        "cannot be opened again",
        "nothing was written",
        "The board left Klipper",
        "Switch the board off and on",
        "seen on USB: 0483:df11 STM32 ROM USB DFU on 1-1.4",
    ] {
        assert!(m.contains(want), "{want}: {m}");
    }
    assert!(!m.contains("intact"), "{m}");
    assert!(f.dev().commands.is_empty());
    assert_only_identify(&f);
}

/// The pre-check of a Klipper UART board checks the backup directory: an
/// unwritable one is refused with nothing sent but identify.
#[test]
fn the_precheck_of_a_klipper_uart_board_checks_the_backup_directory() {
    let d = crate::backup::test_dir("uart-klipper-precheck");
    let file = d.join("a-file");
    std::fs::write(&file, "x").unwrap();
    let mut f = klipper_fake();
    kiseki_link::owner::private_lock_dir_for_tests();
    let r = Request {
        auto_backup: crate::tests_katapult::auto_req(&file.join("backups")).auto_backup,
        ..klipper_req()
    };
    let e = crate::precheck(&plan_of(target(), r), &mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.to_string().contains("--backup-dir"), "{e}");
    assert!(!f.klipper.borrow().rebooted);
    assert_only_identify(&f);
}

/// A port another process holds (a running Klipper host opens it
/// exclusively): refused, nothing sent.
#[test]
fn a_held_uart_port_is_a_klipper_host_to_stop() {
    let mut f = klipper_fake();
    f.open_error = Some("Device or resource busy".into());
    let e = run_with(&mut f, klipper_req()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    let m = e.message.to_string();
    assert!(
        m.contains("a Klipper host (or another program) holds /dev/ttyS1: stop it"),
        "{m}"
    );
    assert!(f.klipper_sent.borrow().is_empty());
    assert!(f.klipper.borrow().ids.is_empty());
}

/// `ks-fw backup` of a Klipper UART board: the same reboot, the record
/// says Klipper.
#[test]
fn backup_of_a_klipper_uart_board() {
    let dir = crate::backup::test_dir("uart-klipper-backup");
    let mut f = klipper_fake();
    let r = Request {
        yes: true,
        accept_unknown_state: true,
        ..crate::backup::test_request(&dir, "main")
    };
    let e = run_backup(&mut f, r);
    // Katapult is no longer seen after COMPLETE: the weak come-back check
    assert!(e.is_ok(), "{:?}", e.err().map(|e| e.message.to_string()));
    assert_read_only_the_window(&f);
    assert_only_identify(&f);
    let rec = crate::backup::test_record(&dir.join("main.backup.kdl"));
    assert!(
        matches!(rec.ran, crate::backup::Ran::Klipper { .. }),
        "{:?}",
        rec.ran
    );
}

/// A Kiseki board and a waiting Katapult are never asked Klipper's
/// identify.
#[test]
fn kiseki_and_katapult_on_a_uart_are_not_asked_klippers_identify() {
    let mut f = UFake::new();
    run(&mut f).unwrap();
    assert!(!f.logged("open klipper"));
    let mut f = UFake::new();
    f.s.borrow_mut().phase = Phase::Boot;
    run_with(
        &mut f,
        Request {
            port: Some(TTY.into()),
            yes: true,
            ..Request::default()
        },
    )
    .unwrap();
    assert!(!f.logged("open klipper"));
    assert!(f.klipper_sent.borrow().is_empty());
}

/// S2 on a UART: a Klipper board backed up, then restored from that pair:
/// Klipper's request, every block written and read back, and the board
/// answers Klipper's identify again (only identify reached it).
#[test]
fn restore_of_a_klipper_uart_board() {
    let dir = crate::backup::test_dir("uart-klipper-restore");
    let mut f = klipper_fake();
    let r = Request {
        yes: true,
        accept_unknown_state: true,
        ..crate::backup::test_request(&dir, "main")
    };
    run_backup(&mut f, r).unwrap();
    let kept = std::fs::read(dir.join("main.bin")).unwrap();
    // something else on the board since, Klipper running it again
    {
        let mut sh = f.s.borrow_mut();
        let dev = &mut sh.port.as_mut().unwrap().dev;
        dev.flash[..64].fill(0x99);
        // a Katapult session of its own again
        dev.completed = false;
    }
    f.klipper.borrow_mut().rebooted = false;
    f.s.borrow_mut().phase = Phase::Klipper;
    let back = f.klipper.clone();
    f.s.borrow_mut().klipper_back = Some(back);
    let spec = crate::restore::load(&dir.join("main.backup.kdl")).unwrap();
    let p = plan_of(
        target(),
        Request {
            restore: Some(spec),
            ..klipper_req()
        },
    );
    let ok = crate::restore(&p, &mut f).unwrap();
    assert!(ok.contains("Restored"), "{ok}");
    assert!(ok.contains("answers Klipper's identify on"), "{ok}");
    let dev = f.dev();
    assert!(dev.completed);
    assert_eq!(&dev.flash[..kept.len()], kept.as_slice());
    assert_only_identify(&f);
}

/// A Klipper board's backup pair in `dir` (`main.bin`), the board running
/// Klipper again afterwards with something else on its flash.
fn klipper_pair(dir: &std::path::Path) -> UFake {
    let mut f = klipper_fake();
    let r = Request {
        yes: true,
        accept_unknown_state: true,
        ..crate::backup::test_request(dir, "main")
    };
    run_backup(&mut f, r).unwrap();
    {
        let mut sh = f.s.borrow_mut();
        let dev = &mut sh.port.as_mut().unwrap().dev;
        dev.flash[..64].fill(0x99);
        dev.completed = false;
    }
    f.klipper.borrow_mut().rebooted = false;
    f.s.borrow_mut().phase = Phase::Klipper;
    let back = f.klipper.clone();
    f.s.borrow_mut().klipper_back = Some(back);
    f
}

/// Over a UART nothing of the identity is compared: a record of another
/// device is refused before anything is sent, whatever the flags (review
/// finding 2).
#[test]
fn a_uart_restore_of_another_device_is_refused_before_anything() {
    let dir = crate::backup::test_dir("uart-restore-other");
    let mut f = klipper_pair(&dir);
    let mut spec = crate::restore::load(&dir.join("main.bin")).unwrap();
    spec.record.device = Some("toolhead".into());
    let sent = f.klipper.borrow().ids.len();
    let p = plan_of(
        target(),
        Request {
            restore: Some(spec),
            ..klipper_req()
        },
    );
    let e = crate::restore(&p, &mut f).unwrap_err();
    assert_eq!(e.nothing, Some(crate::NOTHING_TOUCHED));
    let m = e.message.to_string();
    assert!(
        m.contains("device `toolhead`, this is device `main`"),
        "{m}"
    );
    assert!(m.contains("over a UART"), "{m}");
    assert_eq!(f.klipper.borrow().ids.len(), sent, "something was sent");
    assert!(!f.dev().completed);
}

/// A whole printer's restore on a terminal with --accept-unknown-state:
/// its one question does not answer a UART board's own questions (the
/// unchecked identity, and Klipper's unknown state asked after the warning
/// that Katapult must be installed); the restore goes ahead once each is
/// answered (review finding 3).
#[test]
fn restore_every_asks_each_boards_own_questions() {
    kiseki_link::owner::private_lock_dir_for_tests();
    let dir = crate::backup::test_dir("uart-restore-every");
    let mut f = klipper_pair(&dir);
    f.s.borrow_mut().log.clear();
    f.interactive = true;
    let spec = crate::restore::load(&dir.join("main.bin")).unwrap();
    let p = plan_of(
        target(),
        Request {
            restore: Some(spec),
            accept_unknown_state: true,
            ..Request::default()
        },
    );
    crate::restore_every(&[p], &[], &mut f).unwrap();
    let log = f.log();
    let asks: Vec<usize> = (0..log.len())
        .filter(|&i| log[i].starts_with("ask"))
        .collect();
    assert_eq!(asks.len(), 3, "{log:?}");
    let warned = log
        .iter()
        .rposition(|l| l.contains("Katapult must be installed"))
        .unwrap();
    assert!(warned < asks[2], "{log:?}");
    assert!(
        log[..asks[1]]
            .iter()
            .any(|l| l.contains("is not checked against")),
        "{log:?}"
    );
    assert!(f.dev().completed);
}
