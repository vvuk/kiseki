// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Plan resolution and every refusal of the flow, against a fake machine in
//! virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use crate::env::{BoardState, Env, ExtCommand, Session};
use kiseki_proto::identity::Identity;
use kiseki_proto::{DeviceId, FirmwareVersion, PROTOCOL_VERSION, SCHEMA_HASH};
use kiseki_time::{Clock, World};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const HASH: u64 = 0x015c_0944_9abc_def0;
/// The chip UID of the board in the fakes.
const UID: [u8; 12] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];

/// `probe-rs read b32 ... 3` output of a UID.
fn words(uid: &[u8; 12]) -> String {
    let w: Vec<String> = uid
        .chunks(4)
        .map(|c| format!("{:08x}", u32::from_le_bytes([c[0], c[1], c[2], c[3]])))
        .collect();
    format!("{}\n", w.join(" "))
}

fn target(id: &str) -> Target {
    Target {
        device: Some("mcu".into()),
        id: Some(id.into()),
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
        app_start: 0x0800_2000,
        flash_end: 0x0808_0000,
    }
}

fn probe_req() -> Request {
    Request {
        method: Some(Method::ProbeRs),
        ..Default::default()
    }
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

#[derive(Clone)]
struct Dev {
    ident: Option<Identity>,
    state: Result<BoardState, String>,
    usb: Option<String>,
}

fn dev(id: &str, hash: u64) -> Dev {
    Dev {
        ident: Some(ident(id, hash, SCHEMA_HASH)),
        state: Ok(BoardState {
            uid_hash: Some(kiseki_proto::identity::uid_hash(&UID)),
            ..Default::default()
        }),
        usb: Some("1-1.3".into()),
    }
}

type Log = Rc<RefCell<Vec<String>>>;

struct Fake {
    clock: Clock,
    /// path -> device, before and after the reset
    now: HashMap<String, (String, Dev)>,
    after: HashMap<String, (String, Dev)>,
    probes: String,
    /// What the probe's UID read returns (`None`: it fails, exit 1).
    probe_uid: Option<[u8; 12]>,
    download: i32,
    reset: i32,
    interactive: bool,
    answer: bool,
    log: Log,
    /// At the first probe listing (after the check): this file gets these
    /// bytes (the user replaces the image).
    replace: Option<(PathBuf, Vec<u8>)>,
    /// What the download's ELF argument held when probe-rs ran.
    downloaded: Option<(PathBuf, Vec<u8>)>,
    /// Private copies (this process's `kiseki-flash-<pid>-*` directories)
    /// seen at each probe-rs call before the download, and at the reset.
    copies_seen: Vec<(String, usize)>,
    /// A signal counted while a tool ran ([`Env::interrupted`]).
    interrupted: bool,
    /// The probe's UID read is interrupted (the user's Ctrl-C while it
    /// runs): the tool is stopped and counts the signal.
    interrupt_uid_read: bool,
}

impl Fake {
    fn new(id: &str) -> Self {
        let mut now = HashMap::new();
        now.insert(
            "/dev/ttyACM0".to_string(),
            (id.to_string(), dev(id, 0x015c_0944_0000_0077)),
        );
        let mut after = HashMap::new();
        after.insert("/dev/ttyACM1".to_string(), (id.to_string(), dev(id, HASH)));
        Fake {
            clock: World::new(1),
            now,
            after,
            probes: "[0]: J-Link (J-Link) -- 1366:0101:000801 (J-Link)\n".into(),
            probe_uid: Some(UID),
            download: 0,
            reset: 0,
            interactive: false,
            answer: false,
            log: Rc::new(RefCell::new(Vec::new())),
            replace: None,
            downloaded: None,
            copies_seen: Vec::new(),
            interrupted: false,
            interrupt_uid_read: false,
        }
    }
    fn log(&self) -> Vec<String> {
        self.log.borrow().clone()
    }
    fn ran_tool(&self) -> bool {
        self.log()
            .iter()
            .any(|l| l.starts_with("run probe-rs download") || l.starts_with("run probe-rs reset"))
    }
    fn sent_beyond_reads(&self) -> bool {
        self.log().iter().any(|l| {
            !(l.starts_with("open")
                || l.starts_with("identify")
                || l.starts_with("state")
                || l.starts_with("say")
                || l.starts_with("capture")
                || l.starts_with("ask"))
        })
    }
}

struct FakeSession {
    dev: Dev,
    path: String,
    log: Log,
}

impl Session for FakeSession {
    fn identify(&mut self) -> Result<Identity, String> {
        self.log
            .borrow_mut()
            .push(format!("identify {}", self.path));
        self.dev.ident.ok_or_else(|| "timeout".into())
    }
    fn read_state(&mut self) -> Result<BoardState, String> {
        self.log.borrow_mut().push(format!("state {}", self.path));
        self.dev.state.clone()
    }
}

impl Env for Fake {
    fn clock(&self) -> Clock {
        self.clock.clone()
    }
    fn usb_devices(&self) -> Vec<(String, PathBuf)> {
        let mut v: Vec<_> = self
            .now
            .iter()
            .map(|(p, (i, _))| (i.clone(), PathBuf::from(p)))
            .collect();
        v.sort();
        v
    }
    fn usb_path(&self, path: &Path) -> Option<String> {
        self.now
            .get(&path.display().to_string())
            .and_then(|(_, d)| d.usb.clone())
    }
    fn open(&mut self, path: &str) -> Result<Box<dyn Session>, String> {
        self.log.borrow_mut().push(format!("open {path}"));
        let (_, d) = self
            .now
            .get(path)
            .ok_or_else(|| format!("{path}: no such file"))?;
        Ok(Box::new(FakeSession {
            dev: d.clone(),
            path: path.into(),
            log: self.log.clone(),
        }))
    }
    fn run(&mut self, cmd: &ExtCommand, _t: std::time::Duration) -> Result<Option<i32>, String> {
        self.log.borrow_mut().push(format!("run {}", cmd.render()));
        self.copies_seen
            .push((cmd.args[0].clone(), private_copies()));
        if cmd.args[0] == "download" {
            if let Some(a) = cmd.args.last() {
                let path = PathBuf::from(a);
                self.downloaded = Some((path.clone(), std::fs::read(&path).unwrap_or_default()));
            }
            return Ok(Some(self.download));
        }
        if self.reset == 0 {
            self.now = std::mem::take(&mut self.after);
        }
        Ok(Some(self.reset))
    }
    fn capture(
        &mut self,
        cmd: &ExtCommand,
        _t: std::time::Duration,
    ) -> Result<(Option<i32>, String), String> {
        self.log
            .borrow_mut()
            .push(format!("capture {}", cmd.render()));
        if cmd.args[0] == "read" {
            if self.interrupt_uid_read {
                self.interrupted = true;
                return Err(format!("interrupted: `{}` was stopped", cmd.render()));
            }
            return Ok(match self.probe_uid {
                Some(u) => (Some(0), words(&u)),
                None => (Some(1), String::new()),
            });
        }
        self.copies_seen
            .push((cmd.args[0].clone(), private_copies()));
        if let Some((path, bytes)) = self.replace.take() {
            std::fs::write(path, bytes).unwrap();
        }
        Ok((Some(0), self.probes.clone()))
    }
    fn interactive(&self) -> bool {
        self.interactive
    }
    fn interrupted(&self) -> bool {
        self.interrupted || INTR.with(Cell::get)
    }
}
impl kiseki_term::Term for Fake {
    fn line(&mut self, line: &str) {
        self.log
            .borrow_mut()
            .push(format!("say {}", kiseki_term::plain(line)));
    }
    fn confirm(&mut self, prompt: &str) -> bool {
        self.log.borrow_mut().push(format!("ask {prompt}"));
        self.answer
    }
}

/// This process's private copy directories (`private::PrivateCopy`) that
/// hold an `image.elf` now.
fn private_copies() -> usize {
    let tag = format!("kiseki-flash-{}-", std::process::id());
    std::fs::read_dir(std::env::temp_dir())
        .map(|d| {
            d.flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with(&tag))
                .filter(|e| e.path().join("image.elf").exists())
                .count()
        })
        .unwrap_or(0)
}

fn run(t: Target, r: Request, f: &mut Fake) -> Result<String, Failure> {
    kiseki_link::owner::private_lock_dir_for_tests();
    let mut p = plan(t, r)?;
    p.timeouts.come_back = std::time::Duration::from_secs(2);
    flash(&p, f)
}

// ---- method and plan ----

#[test]
fn method_table() {
    let mut t = target("a");
    // Katapult on USB: built (slice 2), the default for this board.
    assert_eq!(
        plan(t.clone(), Request::default()).unwrap().method,
        Method::Katapult
    );
    t.link = LinkClass::Can;
    // Katapult on CAN: built (slice 4); the interface must be known.
    assert!(
        plan(t.clone(), Request::default())
            .unwrap_err()
            .message
            .to_string()
            .contains("--can-interface")
    );
    let mut tc = t.clone();
    tc.can_interface = Some("can0".into());
    let pc = plan(tc, Request::default()).unwrap();
    assert_eq!(pc.method, Method::Katapult);
    assert!(matches!(pc.finding, Finding::Can { .. }));
    t.link = LinkClass::Uart;
    assert!(
        plan(t.clone(), Request::default())
            .unwrap_err()
            .message
            .to_string()
            .contains("UART")
    );
    t.link = LinkClass::Usb;
    t.bootloader = "sd-card".into();
    assert!(
        plan(t.clone(), Request::default())
            .unwrap_err()
            .message
            .to_string()
            .contains("firmware.bin")
    );
    t.bootloader = "none".into();
    let p = plan(t.clone(), Request::default()).unwrap();
    assert_eq!(p.method, Method::ProbeRs);
    let e = plan(
        t.clone(),
        Request {
            method: Some(Method::Katapult),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(
        e.message
            .to_string()
            .contains("linked at the start of flash"),
        "{e}"
    );
    t.rp2040 = true;
    assert_eq!(
        plan(t.clone(), Request::default()).unwrap().method,
        Method::Rp2040Rom
    );
    // the override wins over every row
    assert_eq!(
        plan(t.clone(), probe_req()).unwrap().method,
        Method::ProbeRs
    );
    t.bootloader = "sd-card".into();
    assert_eq!(plan(t, probe_req()).unwrap().method, Method::ProbeRs);
}

#[test]
fn gd32_probe_chip_and_bootloader_reset_catch() {
    let mut t = target("a");
    t.chip = "GD32F425RE".into();
    t.link = LinkClass::Usb;
    let run = |t: &Target| {
        plan(
            t.clone(),
            Request {
                run: true,
                probe: Some("1366:0101".into()),
                ..probe_req()
            },
        )
        .unwrap()
        .describe()
    };
    let d = run(&t);
    assert!(d.contains("--chip STM32F407VE"), "{d}");
    assert!(!d.contains("GD32F425RE --probe"), "{d}");
    assert!(d.contains("--no-catch-reset"), "{d}");
    t.bootloader = "none".into();
    assert!(!run(&t).contains("--no-catch-reset"));
}

#[test]
fn gd32_other_flash_sizes_and_sd_card_loader() {
    let mut t = target("a");
    t.chip = "GD32F425RG".into();
    let e = plan(t.clone(), probe_req()).unwrap_err();
    let m = e.message.to_string();
    assert!(m.contains("no probe-rs target is known"), "{m}");
    // the Katapult-only flag
    t.chip = "STM32G0B1RE".into();
    t.bootloader = "sd-card".into();
    assert!(!t.behind_bootloader());
    t.bootloader = "katapult".into();
    assert!(t.behind_bootloader());
}

#[test]
fn probe_flash_on_uart_says_why() {
    let mut t = target("a");
    t.link = LinkClass::Uart;
    let e = plan(t, probe_req()).unwrap_err();
    let m = e.message.to_string();
    assert!(m.contains("UART link is not built yet"), "{m}");
    assert!(m.contains("debug-run --dead-board"), "{m}");
}

#[test]
fn plan_refusals_and_finding() {
    let mut t = target("a");
    t.link = LinkClass::Can;
    let e = plan(t, probe_req()).unwrap_err();
    assert!(
        e.message.to_string().contains("CAN link is not built yet"),
        "{e}"
    );
    let mut t = target("a");
    t.id = None;
    let e = plan(t.clone(), probe_req()).unwrap_err();
    assert!(e.message.to_string().contains("--port"), "{e}");
    let p = plan(
        t,
        Request {
            port: Some("/dev/ttyACM3".into()),
            ..probe_req()
        },
    )
    .unwrap();
    assert_eq!(p.finding, Finding::Port("/dev/ttyACM3".into()));
    let mut t = target("new");
    t.previous_id = Some("old".into());
    let p = plan(t, probe_req()).unwrap();
    assert_eq!(
        p.finding,
        Finding::ById {
            id: "new".into(),
            previous: Some("old".into())
        }
    );
    let d = p.describe();
    for s in [
        "method        probe-rs (--flash-method)",
        "under its previous id `old`",
        "lock          device id `new` and `old` for the whole run",
        "probe-rs list",
        "probe-rs read --chip STM32G0B1RE --probe <chosen-probe> --non-interactive b32 0x1fff7590 3",
        "probe-rs download --chip STM32G0B1RE --probe <chosen-probe> --non-interactive --verify /fw/kiseki-fw-stm32",
        "probe-rs reset --chip STM32G0B1RE --probe <chosen-probe> --non-interactive",
        "state unknown: asks on a terminal, else refused (--accept-unknown-state)",
        "nothing is touched",
    ] {
        assert!(d.contains(s), "{s} missing:\n{d}");
    }
}

// ---- the flow ----

#[test]
fn success_prints_only_after_the_hash_check() {
    let mut f = Fake::new("ok-1");
    let r = run(target("ok-1"), probe_req(), &mut f).unwrap();
    assert!(r.starts_with("Device is ready as 'ok-1'"), "{r}");
    let log = f.log();
    let i = |s: &str| {
        log.iter()
            .position(|l| l.starts_with(s))
            .unwrap_or_else(|| panic!("{s} in {log:?}"))
    };
    assert!(i("identify /dev/ttyACM0") < i("state") && i("state") < i("capture probe-rs list"));
    assert!(
        i("capture probe-rs list")
            < i(
                "capture probe-rs read --chip STM32G0B1RE --probe 1366:0101:000801 --non-interactive b32 0x1fff7590 3"
            )
    );
    assert!(i("say Identity checked: the chip behind it is mcu") < i("run probe-rs download"));
    assert!(
        i(
            "run probe-rs download --chip STM32G0B1RE --probe 1366:0101:000801 --non-interactive --verify"
        ) < i("run probe-rs reset --chip STM32G0B1RE --probe 1366:0101:000801 --non-interactive")
    );
    assert!(i("run probe-rs reset") < i("identify /dev/ttyACM1"));
}

#[test]
fn not_found_refuses_without_touching() {
    let mut f = Fake::new("other");
    let e = run(target("nf-1"), probe_req(), &mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message
            .to_string()
            .contains("no Kiseki USB device `nf-1`")
            && e.message.to_string().contains("\n  other")
            && e.message.to_string().contains("--dead-board"),
        "{e}"
    );
    assert!(f.log().is_empty(), "{:?}", f.log());
}

#[test]
fn previous_id_is_found_and_announced() {
    let mut f = Fake::new("old-2");
    f.after.clear();
    f.after
        .insert("/dev/ttyACM1".into(), ("new-2".into(), dev("new-2", HASH)));
    let mut t = target("new-2");
    t.previous_id = Some("old-2".into());
    let r = run(t, probe_req(), &mut f).unwrap();
    assert_eq!(r, "Device is ready as 'new-2'");
    assert!(
        f.log()
            .iter()
            .any(|l| l == "say Found under its previous id `old-2`, comes back as `new-2`")
    );
}

#[test]
fn comes_back_under_the_old_id_fails() {
    let mut f = Fake::new("old-3");
    f.after.clear();
    f.after
        .insert("/dev/ttyACM1".into(), ("old-3".into(), dev("old-3", 0x77)));
    let mut t = target("new-3");
    t.previous_id = Some("old-3".into());
    let e = run(t, probe_req(), &mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(
        e.message
            .to_string()
            .contains("did not come back as `new-3`")
            && e.message
                .to_string()
                .contains("still on USB under its old id `old-3`"),
        "{e}"
    );
}

#[test]
fn wrong_hash_after_is_a_failure() {
    let mut f = Fake::new("h-4");
    f.after
        .insert("/dev/ttyACM1".into(), ("h-4".into(), dev("h-4", 0x77)));
    let e = run(target("h-4"), probe_req(), &mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(
        e.message
            .to_string()
            .contains("came back as `h-4` with build hash 0x0000000000000077"),
        "{e}"
    );
}

/// K-505: this run's build hash under the new id, on another schema (a
/// tool built from other sources than the image): still not a success,
/// but the message says the schema differs from the tool's, not that
/// another image runs.
#[test]
fn same_build_hash_on_another_schema_names_the_schema() {
    let mut f = Fake::new("h-4");
    let mut d = dev("h-4", HASH);
    d.ident = Some(ident("h-4", HASH, SCHEMA_HASH ^ 1));
    f.after.insert("/dev/ttyACM1".into(), ("h-4".into(), d));
    let e = run(target("h-4"), probe_req(), &mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    let m = e.message.to_string();
    assert!(
        m.contains(&format!(
            "with this run's build hash {HASH:#018x}, but on schema"
        )) && m.contains("not this tool's")
            && m.contains("most likely written")
            && !m.contains("started an image other than"),
        "{m}"
    );
}

/// K-475: a board that comes back with the right id and build hash but
/// another image id runs other code than the image written: a failure.
/// The right image id passes; an image without one (from before the image
/// id, or never stamped) is not checked, so an old board's `none` passes
/// there.
#[test]
fn wrong_image_id_after_is_a_failure() {
    let dir = std::env::temp_dir().join(format!("kiseki-flash-image-id-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("fw.elf");
    let elf = crate::image::tests::stamped_firmware_elf(0x0800_2000, &[3u8; 256], HASH);
    let want = crate::image::image_id(&elf).unwrap().unwrap();
    std::fs::write(&path, &elf).unwrap();
    let t = Target {
        elf: path.clone(),
        ..target("im-1")
    };
    let back = |image_id| {
        let mut f = Fake::new("im-1");
        let mut d = dev("im-1", HASH);
        d.ident = d.ident.map(|i| Identity { image_id, ..i });
        f.after.insert("/dev/ttyACM1".into(), ("im-1".into(), d));
        f
    };
    // Other code: refused at the come-back.
    let other = kiseki_proto::ImageId::from_u32(want.get() ^ 1);
    let e = run(t.clone(), probe_req(), &mut back(other)).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    let m = e.message.to_string();
    assert!(
        m.contains(&format!("came back with image id {other}, not {want}")),
        "{m}"
    );
    // Firmware older than the image id reports none: also not the image.
    let e = run(
        t.clone(),
        probe_req(),
        &mut back(kiseki_proto::ImageId::NONE),
    )
    .unwrap_err();
    assert!(e.message.to_string().contains("image id none"), "{e}");
    // The image written.
    let ok = run(t.clone(), probe_req(), &mut back(want)).unwrap();
    assert!(ok.contains("ready as"), "{ok}");
    // An image from before the image id: not checked.
    std::fs::write(
        &path,
        crate::image::tests::firmware_elf(0x0800_2000, &[3u8; 256], HASH),
    )
    .unwrap();
    run(t.clone(), probe_req(), &mut back(other)).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// K-475 with K-505: this run's build hash under the new id on another
/// schema, from an image with an image id. The image id decides (user
/// decision 2026-12-15): the id written is a success with a notice that
/// only the schema differs; another id (or none) is the image-id failure.
/// Without an id in the image K-505's message stays (the test above).
#[test]
fn another_schema_is_decided_by_the_image_id() {
    let dir = std::env::temp_dir().join(format!("kiseki-flash-schema-id-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("fw.elf");
    let elf = crate::image::tests::stamped_firmware_elf(0x0800_2000, &[3u8; 256], HASH);
    let want = crate::image::image_id(&elf).unwrap().unwrap();
    std::fs::write(&path, &elf).unwrap();
    let t = Target {
        elf: path.clone(),
        ..target("im-9")
    };
    let back = |image_id| {
        let mut f = Fake::new("im-9");
        let mut d = dev("im-9", HASH);
        d.ident = Some(Identity {
            image_id,
            ..ident("im-9", HASH, SCHEMA_HASH ^ 1)
        });
        f.after.insert("/dev/ttyACM1".into(), ("im-9".into(), d));
        f
    };
    // The image written: a success, the schema named in a notice.
    let mut f = back(want);
    let ok = run(t.clone(), probe_req(), &mut f).unwrap();
    assert!(ok.contains("ready as 'im-9'"), "{ok}");
    assert!(
        f.log().iter().any(
            |l| l.contains("came back with the image id of the image written")
                && l.contains("not this tool's")
        ),
        "{:#?}",
        f.log()
    );
    // Other code, or no id: the image-id failure, not "most likely written".
    for got in [
        kiseki_proto::ImageId::from_u32(want.get() ^ 1),
        kiseki_proto::ImageId::NONE,
    ] {
        let e = run(t.clone(), probe_req(), &mut back(got)).unwrap_err();
        assert_eq!(e.kind, ExitKind::Failed);
        let m = e.message.to_string();
        assert!(
            m.contains(&format!("came back with image id {got}, not {want}"))
                && !m.contains("most likely written"),
            "{m}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// K-475 review finding 3: an image without a usable image id says that
/// the come-back cannot compare ids (unstamped, from before the image id,
/// or a malformed static in an image built here); a prebuilt `--elf` with
/// a malformed static is refused before anything is touched.
#[test]
fn an_image_without_a_usable_image_id_is_named() {
    let dir = std::env::temp_dir().join(format!("kiseki-flash-no-id-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("fw.elf");
    let t = Target {
        elf: path.clone(),
        ..target("ni-1")
    };
    let note = "the come-back check cannot compare image ids for it";
    let back = || {
        let mut f = Fake::new("ni-1");
        let d = dev("ni-1", HASH);
        f.after.insert("/dev/ttyACM1".into(), ("ni-1".into(), d));
        f
    };
    let hash_sym = (
        "_RNvCs646AefCybHB_15kiseki_fw_stm3216IMAGE_BUILD_HASH",
        0x0800_2010,
        8,
    );
    let mut code = [3u8; 256];
    code[16..24].copy_from_slice(&HASH.to_le_bytes());
    // As the firmware is built: `ImageId::UNSTAMPED`.
    code[24..28].copy_from_slice(&[0xff; 4]);
    let unstamped = crate::image::tests::elf_with_symbols(
        &[(0x0800_2000, &code)],
        &[hash_sym, ("IMAGE_ID", 0x0800_2018, 4)],
    );
    let malformed = crate::image::tests::elf_with_symbols(
        &[(0x0800_2000, &code)],
        &[hash_sym, ("IMAGE_ID", 0x0800_2018, 8)],
    );
    for (what, elf) in [
        (
            "from before the image id",
            crate::image::tests::firmware_elf(0x0800_2000, &[3u8; 256], HASH),
        ),
        ("never stamped", unstamped),
        ("malformed, built here", malformed.clone()),
    ] {
        std::fs::write(&path, &elf).unwrap();
        let mut f = back();
        run(t.clone(), probe_req(), &mut f).unwrap();
        assert!(
            f.log()
                .iter()
                .any(|l| l.contains("mcu: the image has no image id") && l.contains(note)),
            "{what}: {:#?}",
            f.log()
        );
    }
    // A stamped image: no such line.
    std::fs::write(
        &path,
        crate::image::tests::stamped_firmware_elf(0x0800_2000, &[3u8; 256], HASH),
    )
    .unwrap();
    let mut f = back();
    let want = crate::image::image_id(&std::fs::read(&path).unwrap())
        .unwrap()
        .unwrap();
    f.after
        .get_mut("/dev/ttyACM1")
        .unwrap()
        .1
        .ident
        .as_mut()
        .unwrap()
        .image_id = want;
    run(t.clone(), probe_req(), &mut f).unwrap();
    assert!(!f.log().iter().any(|l| l.contains(note)), "{:#?}", f.log());
    // A prebuilt image with a malformed static: refused, nothing touched.
    std::fs::write(&path, &malformed).unwrap();
    let mut f = back();
    let e = run(
        Target {
            prebuilt: true,
            bridge: None,
            ..t.clone()
        },
        probe_req(),
        &mut f,
    )
    .unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message
            .to_string()
            .contains("not an image built by `ks-fw`"),
        "{e}"
    );
    assert!(f.log().is_empty(), "{:?}", f.log());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn never_comes_back_is_a_failure_after_the_timeout() {
    let mut f = Fake::new("nb-5");
    f.after.clear();
    let t0 = f.clock.now();
    let e = run(target("nb-5"), probe_req(), &mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(
        e.message.to_string().contains("did not come back")
            && e.message.to_string().contains("within 2 s"),
        "{e}"
    );
    assert!(f.clock.now() - t0 >= std::time::Duration::from_secs(2));
}

#[test]
fn another_usb_path_after_is_a_failure() {
    let mut f = Fake::new("up-6");
    let mut d = dev("up-6", HASH);
    d.usb = Some("1-2".into());
    f.after.insert("/dev/ttyACM1".into(), ("up-6".into(), d));
    let e = run(target("up-6"), probe_req(), &mut f).unwrap_err();
    assert!(
        e.message
            .to_string()
            .contains("appeared on USB 1-2, not on 1-1.3"),
        "{e}"
    );
}

#[test]
fn tool_failures_are_failures_with_recovery() {
    let mut f = Fake::new("tf-7");
    f.download = 1;
    let e = run(target("tf-7"), probe_req(), &mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(
        e.message.to_string().contains("download` failed (exit 1)")
            && e.message.to_string().contains("partly written")
            && e.message.to_string().contains("run this again"),
        "{e}"
    );
    assert!(!f.log().iter().any(|l| l.contains("run probe-rs reset")));
    let mut f = Fake::new("tf-8");
    f.reset = 2;
    let e = run(target("tf-8"), probe_req(), &mut f).unwrap_err();
    assert!(
        e.message.to_string().contains("reset` failed (exit 2)")
            && e.message.to_string().contains("power-cycle"),
        "{e}"
    );
}

fn refused_untouched(f: &Fake, e: &Failure) {
    assert_eq!(e.kind, ExitKind::Refused, "{e}");
    assert!(!f.ran_tool(), "{:?}", f.log());
    assert!(!f.sent_beyond_reads(), "{:?}", f.log());
}

#[test]
fn moving_is_refused_even_forced() {
    let mut f = Fake::new("mv-9");
    f.now.get_mut("/dev/ttyACM0").unwrap().1.state = Ok(BoardState {
        uid_hash: Some(kiseki_proto::identity::uid_hash(&UID)),
        moving: vec![1],
        enabled: vec![1],
    });
    let e = run(
        target("mv-9"),
        Request {
            force_release: true,
            ..probe_req()
        },
        &mut f,
    )
    .unwrap_err();
    assert!(
        e.message.to_string().contains("is moving (motor 1")
            && e.message.to_string().contains("never reset"),
        "{e}"
    );
    refused_untouched(&f, &e);
}

#[test]
fn enabled_driver_refused_then_forced() {
    let mut f = Fake::new("en-11");
    f.now.get_mut("/dev/ttyACM0").unwrap().1.state = Ok(BoardState {
        uid_hash: Some(kiseki_proto::identity::uid_hash(&UID)),
        enabled: vec![2],
        ..Default::default()
    });
    let e = run(target("en-11"), probe_req(), &mut f).unwrap_err();
    assert!(
        e.message
            .to_string()
            .contains("motor 2 is enabled and holding; resetting releases it")
            && e.message.to_string().contains("--force-release"),
        "{e}"
    );
    refused_untouched(&f, &e);
    let mut f = Fake::new("en-12");
    f.now.get_mut("/dev/ttyACM0").unwrap().1.state = Ok(BoardState {
        uid_hash: Some(kiseki_proto::identity::uid_hash(&UID)),
        enabled: vec![2],
        ..Default::default()
    });
    run(
        target("en-12"),
        Request {
            force_release: true,
            ..probe_req()
        },
        &mut f,
    )
    .unwrap();
    assert!(
        f.log()
            .iter()
            .any(|l| l.starts_with("say mcu: motor 2 is enabled and holding (--force-release)")),
        "{:?}",
        f.log()
    );
}

#[test]
fn unknown_state_non_interactive_refuses_interactive_asks() {
    let mk = |id: &str| {
        let mut f = Fake::new(id);
        f.now.get_mut("/dev/ttyACM0").unwrap().1.ident =
            Some(ident(id, 0x015c_0944_0000_0077, 0xdead));
        f
    };
    let mut f = mk("us-13");
    let e = run(target("us-13"), probe_req(), &mut f).unwrap_err();
    assert!(
        e.message.to_string().contains("state unknown")
            && e.message.to_string().contains("another schema")
            && e.message.to_string().contains("--accept-unknown-state"),
        "{e}"
    );
    refused_untouched(&f, &e);
    assert!(
        !f.log().iter().any(|l| l.starts_with("state")),
        "no state read on another schema"
    );
    let mut f = mk("us-14");
    f.interactive = true;
    let e = run(target("us-14"), probe_req(), &mut f).unwrap_err();
    refused_untouched(&f, &e);
    assert!(f.log().iter().any(|l| l.starts_with("ask Continue?")));
    let mut f = mk("us-15");
    f.interactive = true;
    f.answer = true;
    run(target("us-15"), probe_req(), &mut f).unwrap();
    // one question only
    assert_eq!(f.log().iter().filter(|l| l.starts_with("ask")).count(), 1);
    // One confirmation line: the state is unknown, and no other reset
    // warning would be true here (finding 12).
    assert_eq!(
        f.log()
            .iter()
            .filter(|l| l.contains("the state of mcu is unknown"))
            .count(),
        1,
        "{:?}",
        f.log()
    );
    // Finding 3: --force-release and --yes never accept an unknown state.
    let mut f = mk("us-16");
    let e = run(
        target("us-16"),
        Request {
            force_release: true,
            yes: true,
            probe: Some("1366:0101".into()),
            ..probe_req()
        },
        &mut f,
    )
    .unwrap_err();
    assert!(
        e.message.to_string().contains("--accept-unknown-state"),
        "{e}"
    );
    refused_untouched(&f, &e);
    // The explicit flag does; the identity (not readable on another
    // schema) still needs --probe with --yes.
    let mut f = mk("us-16b");
    let e = run(
        target("us-16b"),
        Request {
            accept_unknown_state: true,
            yes: true,
            ..probe_req()
        },
        &mut f,
    )
    .unwrap_err();
    assert!(
        e.message.to_string().contains("identity not checked"),
        "{e}"
    );
    refused_untouched(&f, &e);
    let mut f = mk("us-16c");
    run(
        target("us-16c"),
        Request {
            accept_unknown_state: true,
            yes: true,
            probe: Some("1366:0101".into()),
            ..probe_req()
        },
        &mut f,
    )
    .unwrap();
    assert!(!f.log().iter().any(|l| l.to_lowercase().contains("heater")));
}

#[test]
fn interactive_confirmation_and_yes() {
    let mut f = Fake::new("cf-17");
    f.interactive = true;
    let e = run(target("cf-17"), probe_req(), &mut f).unwrap_err();
    assert!(e.message.to_string().contains("not confirmed"), "{e}");
    refused_untouched(&f, &e);
    let mut f = Fake::new("cf-18");
    f.interactive = true;
    run(
        target("cf-18"),
        Request {
            yes: true,
            ..probe_req()
        },
        &mut f,
    )
    .unwrap();
    assert!(!f.log().iter().any(|l| l.starts_with("ask")));
}

#[test]
fn probes_zero_two_and_selected() {
    let two = "The following debug probes were found:\n[0]: J-Link (J-Link) -- 1366:0101:000801 (J-Link)\n[1]: STLink V2 -- 0483:3748:55FF (ST-LINK)\n";
    let mut f = Fake::new("pr-19");
    f.probes = two.into();
    let e = run(target("pr-19"), probe_req(), &mut f).unwrap_err();
    assert!(
        e.message
            .to_string()
            .contains("2 debug probes are attached")
            && e.message.to_string().contains("0483:3748:55FF")
            && e.message.to_string().contains("--probe"),
        "{e}"
    );
    refused_untouched(&f, &e);
    let mut f = Fake::new("pr-20");
    f.probes = "No debug probes were found.\n".into();
    let e = run(target("pr-20"), probe_req(), &mut f).unwrap_err();
    assert!(
        e.message.to_string().contains("no debug probe found"),
        "{e}"
    );
    refused_untouched(&f, &e);
    let mut f = Fake::new("pr-21");
    f.probes = two.into();
    run(
        target("pr-21"),
        Request {
            probe: Some("0483:3748".into()),
            ..probe_req()
        },
        &mut f,
    )
    .unwrap();
    assert!(f.log().iter().any(|l| {
        l.contains("download --chip STM32G0B1RE --probe 0483:3748:55FF --non-interactive")
    }));
    let mut f = Fake::new("pr-22");
    let e = run(
        target("pr-22"),
        Request {
            probe: Some("0483:3748".into()),
            ..probe_req()
        },
        &mut f,
    )
    .unwrap_err();
    assert!(
        e.message
            .to_string()
            .contains("no debug probe matches --probe 0483:3748"),
        "{e}"
    );
    refused_untouched(&f, &e);
}

#[test]
fn wrong_device_on_the_port_is_refused() {
    let mut f = Fake::new("someone-else");
    let e = run(
        target("wd-23"),
        Request {
            port: Some("/dev/ttyACM0".into()),
            ..probe_req()
        },
        &mut f,
    )
    .unwrap_err();
    assert!(
        e.message
            .to_string()
            .contains("is `someone-else`, not mcu (`wd-23`"),
        "{e}"
    );
    refused_untouched(&f, &e);
}

#[test]
fn dead_board_needs_the_flag_and_then_force_or_a_prompt() {
    let mut f = Fake::new("db-24");
    f.now.get_mut("/dev/ttyACM0").unwrap().1.ident = None;
    let e = run(target("db-24"), probe_req(), &mut f).unwrap_err();
    assert!(
        e.message.to_string().contains("does not answer Identify")
            && e.message.to_string().contains("--dead-board"),
        "{e}"
    );
    refused_untouched(&f, &e);
    let mut f = Fake::new("x");
    f.now.clear();
    f.after
        .insert("/dev/ttyACM1".into(), ("db-25".into(), dev("db-25", HASH)));
    let e = run(
        target("db-25"),
        Request {
            dead_board: true,
            ..probe_req()
        },
        &mut f,
    )
    .unwrap_err();
    assert!(e.message.to_string().contains("state unknown"), "{e}");
    refused_untouched(&f, &e);
    let mut f = Fake::new("x");
    f.now.clear();
    f.after
        .insert("/dev/ttyACM1".into(), ("db-26".into(), dev("db-26", HASH)));
    // Finding 3: not a quiet path any more.
    let e = run(
        target("db-26"),
        Request {
            dead_board: true,
            force_release: true,
            yes: true,
            ..probe_req()
        },
        &mut f,
    )
    .unwrap_err();
    assert!(
        e.message.to_string().contains("state unknown")
            && e.message.to_string().contains("--accept-unknown-state"),
        "{e}"
    );
    refused_untouched(&f, &e);
    let mut f = Fake::new("x");
    f.now.clear();
    f.after
        .insert("/dev/ttyACM1".into(), ("db-27".into(), dev("db-27", HASH)));
    run(
        target("db-27"),
        Request {
            dead_board: true,
            accept_unknown_state: true,
            yes: true,
            probe: Some("1366:0101:000801".into()),
            ..probe_req()
        },
        &mut f,
    )
    .unwrap();
    let log = f.log();
    assert!(
        log.iter()
            .any(|l| l.contains("Identity not checked: the board did not answer on its link")),
        "{log:?}"
    );
    assert!(!log.iter().any(|l| l.contains("probe-rs read")), "{log:?}");
}

/// A chip-suffixed image on a dead board (state unknown, nothing reported
/// over the link): the UID is still read through the probe, and a chip
/// that gives another suffix is refused before anything is written; the
/// right chip is flashed. If the UID cannot be read, the run says the
/// suffix is not checked, and a board of the kind coming back under
/// another suffix is named as possibly the wrong board flashed (ksk-mxnz
/// review finding 3).
#[test]
fn chip_suffix_is_checked_through_the_probe_when_the_state_is_unknown() {
    let suffix = |uid: &[u8; 12]| {
        String::from_utf8(
            kiseki_proto::identity::chip_suffix(kiseki_proto::identity::uid_hash(uid))
                .unwrap()
                .to_vec(),
        )
        .unwrap()
    };
    let mut other = UID;
    other[0] = 0x99;
    let (mine, theirs) = (suffix(&UID), suffix(&other));
    assert_ne!(mine, theirs);
    let id = format!("tool-{mine}");
    let t = || Target {
        chip_suffix: true,
        ..target(&id)
    };
    let req = || Request {
        dead_board: true,
        accept_unknown_state: true,
        yes: true,
        probe: Some("1366:0101:000801".into()),
        ..probe_req()
    };
    let dead = |back: &str| {
        let mut f = Fake::new("x");
        f.now.clear();
        f.after
            .insert("/dev/ttyACM1".into(), (back.into(), dev(back, HASH)));
        f
    };
    // The probe is wired to another board of the kind: refused unwritten.
    let mut f = dead(&id);
    f.probe_uid = Some(other);
    let e = run(t(), req(), &mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message
            .to_string()
            .contains("wrong board for device `mcu`")
            && e.message
                .to_string()
                .contains("read through the debug probe 1366:0101:000801")
            && e.message
                .to_string()
                .contains(&format!("the suffix `{theirs}`"))
            && e.message.to_string().contains(&format!("not `{id}`")),
        "{e}"
    );
    refused_untouched(&f, &e);
    // The right chip: checked and flashed.
    let mut f = dead(&id);
    run(t(), req(), &mut f).unwrap();
    let log = f.log();
    assert!(
        log.iter().any(|l| l.contains(&format!(
            "Chip suffix: the chip behind the probe gives `{id}`"
        ))),
        "{log:?}"
    );
    // The UID cannot be read: said, and the come-back names the board.
    let back = format!("tool-{theirs}");
    let mut f = dead(&back);
    f.probe_uid = None;
    let e = run(t(), req(), &mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(
        e.message
            .to_string()
            .contains(&format!("`{back}` is on USB"))
            && e.message
                .to_string()
                .contains("the WRONG BOARD was flashed"),
        "{e}"
    );
    assert!(
        f.log()
            .iter()
            .any(|l| l.contains("Chip suffix not checked")),
        "{:?}",
        f.log()
    );
}

/// A board whose chip id is all zeros (an RP2040 whose flash unique id
/// could not be read, or an erased id) reports a nonzero `uid_hash` but no
/// chip suffix: it comes back as `<prefix>-none`, so a chip-suffixed target
/// refuses it before anything is touched (ksk-mxnz review finding 2).
#[test]
fn a_chip_id_of_zeros_gives_none_and_is_refused() {
    let mut f = Fake::new("tool-1c5d");
    f.now.get_mut("/dev/ttyACM0").unwrap().1.state = Ok(BoardState {
        uid_hash: Some(kiseki_proto::identity::uid_hash(&[0; 12])),
        ..Default::default()
    });
    let t = Target {
        chip_suffix: true,
        ..target("tool-1c5d")
    };
    let e = run(t, probe_req(), &mut f).unwrap_err();
    assert!(
        e.message.to_string().contains("the suffix `none`")
            && e.message
                .to_string()
                .contains("would come back as `tool-none`"),
        "{e}"
    );
    refused_untouched(&f, &e);
}

/// Review fix (ksk-z91r H): an unknown state with an unchecked identity and
/// no terminal is refused ONCE, naming every flag the run needs, so
/// following the message never meets a second refusal for the other one.
#[test]
fn unknown_state_refusal_names_every_flag_needed() {
    let dead = |id: &str| {
        let mut f = Fake::new("x");
        f.now.clear();
        f.after
            .insert("/dev/ttyACM1".into(), (id.into(), dev(id, HASH)));
        f
    };
    let mut f = dead("uk-1");
    let e = run(
        target("uk-1"),
        Request {
            dead_board: true,
            ..probe_req()
        },
        &mut f,
    )
    .unwrap_err();
    assert!(
        e.message.to_string().contains("--accept-unknown-state")
            && e.message
                .to_string()
                .contains("--probe VID:PID:SERIAL --yes"),
        "{e}"
    );
    refused_untouched(&f, &e);
    // Following it: both flags given, the run goes through.
    let mut f = dead("uk-2");
    run(
        target("uk-2"),
        Request {
            dead_board: true,
            accept_unknown_state: true,
            yes: true,
            probe: Some("1366:0101:000801".into()),
            ..probe_req()
        },
        &mut f,
    )
    .unwrap();
    // Only --probe --yes given: the refusal names the state flag alone.
    let mut f = dead("uk-3");
    let e = run(
        target("uk-3"),
        Request {
            dead_board: true,
            yes: true,
            probe: Some("1366:0101:000801".into()),
            ..probe_req()
        },
        &mut f,
    )
    .unwrap_err();
    assert!(
        e.message.to_string().contains("--accept-unknown-state")
            && !e
                .message
                .to_string()
                .contains("--probe VID:PID:SERIAL --yes"),
        "{e}"
    );
    // Only --accept-unknown-state: the identity refusal names --probe --yes.
    let mut f = dead("uk-4");
    let e = run(
        target("uk-4"),
        Request {
            dead_board: true,
            accept_unknown_state: true,
            ..probe_req()
        },
        &mut f,
    )
    .unwrap_err();
    assert!(
        e.message
            .to_string()
            .contains("--probe VID:PID:SERIAL --yes"),
        "{e}"
    );
}

#[test]
fn a_held_identity_lock_refuses_naming_the_owner() {
    use std::io::Write;
    let dir = kiseki_link::owner::private_lock_dir_for_tests();
    let lock = dir.join(kiseki_link::owner::usb_id_lock_name("lk-27"));
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock)
        .unwrap();
    file.try_lock().unwrap();
    file.set_len(0).unwrap();
    writeln!(&file, "pid 4242, ks-printer").unwrap();
    let mut f = Fake::new("lk-27");
    let e = run(target("lk-27"), probe_req(), &mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message
            .to_string()
            .starts_with("mcu is owned by ks-printer (pid 4242)")
            && e.message.to_string().contains("systemctl stop kiseki"),
        "{e}"
    );
    // The help is its own part of the message, rendered as one indented
    // line after the first (K-749).
    assert_eq!(e.message.help.len(), 1, "{e}");
    assert!(e.message.help[0].starts_with("stop it (systemctl stop kiseki"));
    let lines = e.message.lines();
    assert!(lines[0].contains("\x1b[31m"), "{lines:?}");
    assert!(lines[1].starts_with("  help: stop it"), "{lines:?}");
    assert!(f.log().is_empty(), "{:?}", f.log());
    drop(file);
}

// ---- review finding 1: the probe is bound to the board checked ----

#[test]
fn a_probe_wired_to_another_board_is_refused_naming_both() {
    let mut f = Fake::new("id-30");
    let mut other = UID;
    other[0] = 0x99;
    f.probe_uid = Some(other);
    let e = run(
        target("id-30"),
        Request {
            force_release: true,
            yes: true,
            probe: Some("1366:0101".into()),
            ..probe_req()
        },
        &mut f,
    )
    .unwrap_err();
    let want = kiseki_proto::identity::uid_hash(&UID);

    assert!(
        e.message
            .to_string()
            .contains("probe 1366:0101:000801 is not wired to mcu")
            && e.message.to_string().contains("990203040506070809")
            && e.message.to_string().contains(&format!("{want:#018x}")),
        "{e}"
    );
    refused_untouched(&f, &e);
}

#[test]
fn identity_not_checked_needs_a_confirmation_yes_only_with_probe() {
    // The UID read fails (probe-rs refuses it, or another chip).
    let mk = |id: &str| {
        let mut f = Fake::new(id);
        f.probe_uid = None;
        f
    };
    let mut f = mk("in-31");
    let e = run(
        target("in-31"),
        Request {
            yes: true,
            ..probe_req()
        },
        &mut f,
    )
    .unwrap_err();
    assert!(
        e.message.to_string().contains("identity not checked")
            && e.message
                .to_string()
                .contains("is probe 1366:0101:000801 wired to mcu (STM32G0B1RE)")
            && e.message
                .to_string()
                .contains("--probe VID:PID:SERIAL --yes"),
        "{e}"
    );
    refused_untouched(&f, &e);
    assert!(
        f.log().iter().any(
            |l| l.contains("Identity not checked: `probe-rs read` of the UID failed (exit 1)")
        )
    );
    // On a terminal the question is asked even with --yes, naming probe
    // and chip.
    let mut f = mk("in-32");
    f.interactive = true;
    let e = run(
        target("in-32"),
        Request {
            yes: true,
            ..probe_req()
        },
        &mut f,
    )
    .unwrap_err();
    refused_untouched(&f, &e);
    assert!(f.log().iter().any(|l| l == "ask Continue?"));
    let mut f = mk("in-33");
    run(
        target("in-33"),
        Request {
            yes: true,
            probe: Some("1366:0101:000801".into()),
            ..probe_req()
        },
        &mut f,
    )
    .unwrap();
    // A board that reports no UID, and a chip without one.
    let mut f = Fake::new("in-34");
    f.now.get_mut("/dev/ttyACM0").unwrap().1.state = Ok(BoardState::default());
    let e = run(target("in-34"), probe_req(), &mut f).unwrap_err();
    assert!(
        e.message.to_string().contains("identity not checked"),
        "{e}"
    );
    assert!(
        f.log()
            .iter()
            .any(|l| l.contains("Identity not checked: the board reported no unique ID"))
    );
    let mut f = Fake::new("in-35");
    let mut t = target("in-35");
    t.chip = "RP2040".into();
    t.rp2040 = true;
    let e = run(t, probe_req(), &mut f).unwrap_err();
    assert!(
        e.message.to_string().contains("identity not checked"),
        "{e}"
    );
    assert!(!f.log().iter().any(|l| l.contains("probe-rs read")));
}

#[test]
fn the_notice_before_the_write_names_probe_chip_and_board() {
    let mut f = Fake::new("nt-36");
    f.interactive = true;
    f.answer = true;
    run(target("nt-36"), probe_req(), &mut f).unwrap();
    let log = f.log();
    let i = |s: &str| {
        log.iter()
            .position(|l| l.starts_with(s))
            .unwrap_or_else(|| panic!("{s} in {log:?}"))
    };
    let notice = i("say Debug probe: [0]: J-Link");
    assert!(log[notice].contains("STM32G0B1RE"), "{}", log[notice]);
    assert!(i("say Identity checked: the chip behind it is mcu") > notice);
    assert!(i("ask Continue?") < i("run probe-rs download"));
}

/// Delta review finding 4: the probe-read path turns the UID words of the
/// shared vector (as `probe-rs read b32 <base> 3` prints them) into the
/// `uid_hash` the firmware reports for the same UID.
#[test]
fn uid_vector_through_the_probe_read_path() {
    use kiseki_proto::identity::uid_vector::{BYTES, HASH, WORDS};
    let out = format!("{:08x} {:08x} {:08x}\n", WORDS[0], WORDS[1], WORDS[2]);
    let uid = crate::probe::parse_uid_words(&out).unwrap();
    assert_eq!(uid, BYTES);
    assert_eq!(kiseki_proto::identity::uid_hash(&uid), HASH);
}

/// The shared rule for an unchecked identity (user decision 2026-12-02)
/// on probe-rs: --probe with --yes writes without a question, terminal or
/// not; a terminal without --yes asks (yes writes, no touches nothing);
/// no terminal without --yes refuses naming the flags. The notice is
/// printed in every case.
#[test]
fn identity_not_checked_shared_rule_matrix() {
    for interactive in [false, true] {
        for yes in [false, true] {
            for answer in [true, false] {
                if (!interactive || yes) && !answer {
                    continue;
                }
                let mut f = Fake::new("mx-40");
                f.probe_uid = None;
                f.interactive = interactive;
                f.answer = answer;
                let r = run(
                    target("mx-40"),
                    Request {
                        yes,
                        probe: Some("1366:0101:000801".into()),
                        ..probe_req()
                    },
                    &mut f,
                );
                let case = format!("interactive {interactive} yes {yes} answer {answer}");
                let log = f.log();
                let asked = log.iter().any(|l| l.starts_with("ask"));
                let wrote = log.iter().any(|l| l.starts_with("run probe-rs download"));
                assert!(
                    log.iter().any(|l| l.contains("Identity not checked"))
                        && log.iter().any(|l| l.starts_with("say Debug probe:")),
                    "{case}: {log:?}"
                );
                match (interactive, yes, answer) {
                    (_, true, _) => {
                        assert!(r.is_ok(), "{case}: {r:?}");
                        assert!(!asked && wrote, "{case}");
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
                        refused_untouched(&f, &e);
                        assert!(asked, "{case}");
                    }
                    (false, false, _) => {
                        let e = r.unwrap_err();
                        assert!(
                            e.message.to_string().contains("no terminal")
                                && e.message
                                    .to_string()
                                    .contains("--probe VID:PID:SERIAL --yes"),
                            "{case}: {e}"
                        );
                        refused_untouched(&f, &e);
                        assert!(!asked, "{case}");
                    }
                }
            }
        }
    }
}

/// probe-rs with a prebuilt image (`--elf`): the ELF file is read and its
/// identity checked before the board is opened or probe-rs runs.
#[test]
fn prebuilt_image_is_checked_before_probe_rs() {
    let dir = std::env::temp_dir().join(format!("kiseki-flash-prebuilt-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("other.elf");
    std::fs::write(
        &path,
        crate::image::tests::firmware_elf(0x0800_2000, &[3u8; 256], 0x99),
    )
    .unwrap();
    let t = Target {
        prebuilt: true,
        bridge: None,
        elf: path.clone(),
        ..target("a")
    };
    let mut f = Fake::new("a");
    let e = run(t.clone(), probe_req(), &mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.to_string().contains("0x0000000000000099"), "{e}");
    assert!(f.log().is_empty(), "{:?}", f.log());
    // A missing file: refused the same way.
    let mut f = Fake::new("a");
    let e = run(
        Target {
            elf: dir.join("missing.elf"),
            ..t
        },
        probe_req(),
        &mut f,
    )
    .unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.to_string().contains("missing.elf"), "{e}");
    assert!(f.log().is_empty(), "{:?}", f.log());
    let _ = std::fs::remove_dir_all(&dir);
}

/// probe-rs with a prebuilt image replaced after the check (while the run
/// waits, before the write): probe-rs reads a private copy of the checked
/// bytes, never the user's path, and the copy is gone afterwards (review of
/// ksk-uxyw, finding 1).
#[test]
fn prebuilt_image_replaced_after_the_check_is_not_what_probe_rs_writes() {
    let dir = std::env::temp_dir().join(format!("kiseki-flash-replaced-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("fw.elf");
    let checked = crate::image::tests::firmware_elf(0x0800_2000, &[3u8; 256], HASH);
    let other = crate::image::tests::firmware_elf(0x0800_2000, &[4u8; 256], 0x99);
    std::fs::write(&path, &checked).unwrap();
    let t = Target {
        prebuilt: true,
        bridge: None,
        elf: path.clone(),
        ..target("a")
    };
    let mut f = Fake::new("a");
    f.replace = Some((path.clone(), other.clone()));
    let ok = run(t.clone(), probe_req(), &mut f).unwrap();
    assert!(ok.contains("ready as"), "{ok}");
    assert_eq!(
        std::fs::read(&path).unwrap(),
        other,
        "the file was replaced"
    );
    let (written, bytes) = f.downloaded.clone().unwrap();
    assert_ne!(written, path);
    assert_eq!(bytes, checked);
    assert!(!written.exists(), "the private copy is removed");
    // Made just before the download, removed before the reset (review of
    // ksk-uxyw, delta finding 2): none at the earlier probe-rs calls (probe
    // list, UID read) nor at the reset; exactly one at the download.
    let seen = f.copies_seen.clone();
    assert!(
        seen.iter().any(|(c, n)| c == "download" && *n == 1),
        "{seen:?}"
    );
    assert!(seen.iter().any(|(c, _)| c == "reset"), "{seen:?}");
    assert!(
        seen.iter().all(|(c, n)| c == "download" || *n == 0),
        "{seen:?}"
    );
    // An image this run built: probe-rs is given the build output's path.
    let mut f = Fake::new("a");
    run(
        Target {
            prebuilt: false,
            bridge: None,
            ..t
        },
        probe_req(),
        &mut f,
    )
    .unwrap();
    assert_eq!(f.downloaded.unwrap().0, path);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- `debug-run` (ks-fw): the probe-rs pre-flight, then `probe-rs run` ----

fn run_req() -> Request {
    Request {
        run: true,
        ..Default::default()
    }
}

#[test]
fn run_shares_the_probe_preflight_then_runs_instead_of_download() {
    let mut f = Fake::new("ok-1");
    // a Katapult board: `debug-run` still takes the probe
    let r = run(target("ok-1"), run_req(), &mut f).unwrap();
    assert!(r.contains("runs the new image"), "{r}");
    let log = f.log();
    let i = |s: &str| {
        log.iter()
            .position(|l| l.starts_with(s))
            .unwrap_or_else(|| panic!("{s} in {log:?}"))
    };
    assert!(i("identify /dev/ttyACM0") < i("state") && i("state") < i("capture probe-rs list"));
    // The write is `flash`'s (its interrupt handling), then `debug-run` reads it
    // back instead of writing it again (review finding 3).
    assert!(
        i("say Identity checked: the chip behind it is mcu")
            < i(
                "run probe-rs download --chip STM32G0B1RE --probe 1366:0101:000801 --non-interactive --verify /fw/kiseki-fw-stm32"
            )
            && i("run probe-rs download")
                < i(
                    "run probe-rs run --chip STM32G0B1RE --probe 1366:0101:000801 --non-interactive --no-catch-reset --preverify /fw/kiseki-fw-stm32"
                ),
        "{log:?}"
    );
    assert!(!log.iter().any(|l| l.contains("probe-rs reset")));
    assert!(!log.iter().any(|l| l.starts_with("identify /dev/ttyACM1")));
}

#[test]
fn run_is_refused_where_flash_is() {
    let mut f = Fake::new("mv-9");
    f.now.get_mut("/dev/ttyACM0").unwrap().1.state = Ok(BoardState {
        uid_hash: Some(kiseki_proto::identity::uid_hash(&UID)),
        moving: vec![1],
        ..Default::default()
    });
    let e = run(target("mv-9"), run_req(), &mut f).unwrap_err();
    assert!(e.message.to_string().contains("is moving (motor 1"), "{e}");
    refused_untouched(&f, &e);
}

#[test]
fn run_refuses_other_methods_and_the_h750() {
    let e = plan(
        target("x"),
        Request {
            method: Some(Method::Katapult),
            ..run_req()
        },
    )
    .unwrap_err();
    assert!(
        e.message
            .to_string()
            .contains("through a debug probe (probe-rs) only"),
        "{e}"
    );
    let e = plan(
        target("x"),
        Request {
            usb_path: Some("1-1".into()),
            ..run_req()
        },
    )
    .unwrap_err();
    assert!(e.message.to_string().contains("not to `debug-run`"), "{e}");
    let mut t = target("x");
    t.chip = "STM32H750VB".into();
    t.app_start = 0x0802_0000;
    let e = plan(t, run_req()).unwrap_err();
    assert!(
        e.message
            .to_string()
            .contains("outside the flash map probe-rs has"),
        "{e}"
    );
    let p = plan(target("x"), run_req()).unwrap();
    assert_eq!(p.method, Method::ProbeRs);
    assert!(p.describe().contains("`probe-rs run` in the foreground"));
}

/// Review finding 1 (ksk-kxs9): `debug-run` reaches every image the old `run-*`
/// runners did. A board-mode image (no id) with --port reads its state as
/// `flash` does; without --port, and on a CAN or UART link, only
/// --dead-board's probe-only path is left, with its rules (state and
/// identity unknown: a terminal question, or --accept-unknown-state with
/// --probe --yes).
#[test]
fn run_without_an_id_or_on_can_takes_the_dead_board_route() {
    let board_mode = || {
        let mut t = target("x");
        t.id = None;
        t.device = None;
        t
    };
    // No id, no --port, no --dead-board: refused at plan time, naming both ways.
    let e = plan(board_mode(), run_req()).unwrap_err();
    assert!(
        e.message.to_string().contains("no device id")
            && e.message.to_string().contains("--port TTY")
            && e.message.to_string().contains("--dead-board"),
        "{e}"
    );
    // With --port: found and checked on that port, like `flash`.
    let p = plan(
        board_mode(),
        Request {
            port: Some("/dev/ttyACM0".into()),
            ..run_req()
        },
    )
    .unwrap();
    assert_eq!(p.finding, Finding::Port("/dev/ttyACM0".into()));
    let mut f = Fake::new("bm-1");
    let r = run(
        board_mode(),
        Request {
            port: Some("/dev/ttyACM0".into()),
            ..run_req()
        },
        &mut f,
    )
    .unwrap();
    assert!(r.contains("runs the new image"), "{r}");
    assert!(
        f.log()
            .iter()
            .any(|l| l.starts_with("identify /dev/ttyACM0"))
    );
    // With --dead-board: probe only, nothing opened, and the state-unknown
    // rule: refused without a terminal unless --accept-unknown-state ...
    let p = plan(
        board_mode(),
        Request {
            dead_board: true,
            ..run_req()
        },
    )
    .unwrap();
    assert!(matches!(p.finding, Finding::ProbeOnly { .. }));
    let d = p.describe();
    assert!(
        d.contains("not looked for on its link")
            && d.contains("lock          none")
            && !d.contains("Identify;"),
        "{d}"
    );
    let mut f = Fake::new("bm-2");
    let e = run(
        board_mode(),
        Request {
            dead_board: true,
            yes: true,
            force_release: true,
            ..run_req()
        },
        &mut f,
    )
    .unwrap_err();
    assert!(e.message.to_string().contains("state unknown"), "{e}");
    refused_untouched(&f, &e);
    assert!(
        !f.log()
            .iter()
            .any(|l| l.starts_with("open") || l.starts_with("identify"))
    );
    // ... and the identity rule: --accept-unknown-state alone is not enough
    // without a terminal (--probe with --yes) ...
    let mut f = Fake::new("bm-3");
    let e = run(
        board_mode(),
        Request {
            dead_board: true,
            accept_unknown_state: true,
            ..run_req()
        },
        &mut f,
    )
    .unwrap_err();
    assert!(
        e.message.to_string().contains("identity not checked")
            && e.message
                .to_string()
                .contains("--probe VID:PID:SERIAL --yes"),
        "{e}"
    );
    assert!(!f.log().iter().any(|l| l.contains("probe-rs run")));
    // ... with all three it runs, identity reported as not checked.
    let mut f = Fake::new("bm-4");
    run(
        board_mode(),
        Request {
            dead_board: true,
            accept_unknown_state: true,
            yes: true,
            probe: Some("1366:0101:000801".into()),
            ..run_req()
        },
        &mut f,
    )
    .unwrap();
    let log = f.log();
    assert!(
        log.iter().any(|l| l.contains("Identity not checked")),
        "{log:?}"
    );
    assert!(log.iter().any(|l| l.contains("probe-rs run")), "{log:?}");
    assert!(!log.iter().any(|l| l.starts_with("identify")), "{log:?}");
    // An interactive run asks once, naming the unknown state.
    let mut f = Fake::new("bm-5");
    f.interactive = true;
    f.answer = true;
    run(
        board_mode(),
        Request {
            dead_board: true,
            ..run_req()
        },
        &mut f,
    )
    .unwrap();
    assert!(
        f.log().iter().any(|l| l.starts_with("ask ")),
        "{:?}",
        f.log()
    );

    // A CAN board (the EBB36, the Sovol Zero toolhead), with or without an id.
    for id in [Some("tool"), None] {
        let mut t = target("tool");
        t.id = id.map(str::to_string);
        t.link = LinkClass::Can;
        t.board = "btt-ebb36-v1.2".into();
        t.can_interface = Some("can0".into());
        let e = plan(t.clone(), run_req()).unwrap_err();
        assert!(
            e.message.to_string().contains("on a CAN link")
                && e.message.to_string().contains("--dead-board")
                && !e.message.to_string().contains("--port"),
            "{e}"
        );
        let e = plan(
            t.clone(),
            Request {
                port: Some("/dev/ttyACM0".into()),
                dead_board: true,
                ..run_req()
            },
        )
        .unwrap_err();
        assert!(
            e.message
                .to_string()
                .contains("--port names a USB serial device"),
            "{e}"
        );
        let p = plan(
            t.clone(),
            Request {
                dead_board: true,
                ..run_req()
            },
        )
        .unwrap();
        assert!(matches!(p.finding, Finding::ProbeOnly { .. }));
        // no claim on a USB id for a CAN device
        assert!(flow::identity_claims(&p).is_empty());
        let mut f = Fake::new("x");
        run(
            t,
            Request {
                dead_board: true,
                accept_unknown_state: true,
                yes: true,
                probe: Some("1366:0101:000801".into()),
                ..run_req()
            },
            &mut f,
        )
        .unwrap();
        assert!(f.log().iter().any(|l| l.contains("probe-rs run")));
        // `flash` on CAN stays the katapult method's (unchanged)
    }
    // Where the link is reachable nothing changed: an id on USB is still
    // looked for by id, and --dead-board there still means "if it does not
    // answer".
    let p = plan(
        target("ok-2"),
        Request {
            dead_board: true,
            ..run_req()
        },
    )
    .unwrap();
    assert!(matches!(p.finding, Finding::ById { .. }));
}

// ---- the image against the running one (K-622) ----

/// A build hash in the current format: the SKR's word with `cpu`, `link`
/// and the config hash `config`.
fn word_hash(chip: &str, link: kiseki_board::build_word::LinkCode, config: u32) -> u64 {
    use kiseki_board::build_word::{Word, join};
    let bl = kiseki_board::model::Bootloader::Kind {
        kind: "katapult".into(),
        offset: 0x2000,
    };
    join(
        Word::new(chip, 512, &bl, link, "btt-skr-mini-e3-v3.0").encode(),
        config,
    )
}

/// A board that runs `running` and comes back with the target's hash.
fn tiers_case(running: u64, r: Request) -> (Fake, Result<String, Failure>) {
    use kiseki_board::build_word::LinkCode;
    let new = word_hash("STM32G0B1RE", LinkCode::Usb, 1);
    let mut f = Fake::new("w-1");
    f.now
        .insert("/dev/ttyACM0".into(), ("w-1".into(), dev("w-1", running)));
    f.after
        .insert("/dev/ttyACM1".into(), ("w-1".into(), dev("w-1", new)));
    let t = Target {
        build_hash: new,
        ..target("w-1")
    };
    let res = run(t, r, &mut f);
    (f, res)
}

#[test]
fn another_config_hash_is_a_note_and_flashes() {
    use kiseki_board::build_word::LinkCode;
    let (f, r) = tiers_case(word_hash("STM32G0B1RE", LinkCode::Usb, 2), probe_req());
    r.unwrap();
    assert!(
        f.log().iter().any(|l| l.starts_with("say note: the CPU, flash, bootloader, board and link match and the config hash differs (0x00000001 against 0x00000002)")),
        "{:?}",
        f.log()
    );
}

#[test]
fn another_link_kind_needs_allow_link_change() {
    use kiseki_board::build_word::LinkCode;
    let running = word_hash("STM32G0B1RE", LinkCode::Can, 1);
    let (f, r) = tiers_case(running, probe_req());
    let e = r.unwrap_err();
    refused_untouched(&f, &e);
    assert!(
        e.message.to_string().contains("the link kind differs: the image is for STM32G0B1 (512 KiB flash), bootloader at 8 KiB, USB, board btt-skr-mini-e3-v3.0; the board runs STM32G0B1 (512 KiB flash), bootloader at 8 KiB, CAN, board btt-skr-mini-e3-v3.0")
            && e.message.to_string().contains("--allow-link-change"),
        "{e}"
    );
    for r in [
        Request {
            allow_link_change: true,
            ..probe_req()
        },
        Request {
            force_firmware_change: true,
            ..probe_req()
        },
    ] {
        let (f, res) = tiers_case(running, r);
        res.unwrap();
        assert!(
            f.log()
                .iter()
                .any(|l| l.starts_with("say warning: the link kind differs")),
            "{:?}",
            f.log()
        );
    }
}

#[test]
fn another_cpu_needs_force_firmware_change() {
    use kiseki_board::build_word::LinkCode;
    let running = word_hash("STM32H750VB", LinkCode::Usb, 1);
    let (f, r) = tiers_case(running, probe_req());
    let e = r.unwrap_err();
    refused_untouched(&f, &e);
    assert!(
        e.message.to_string().contains("the CPU, board differ")
            && e.message.to_string().contains("the board runs STM32H750")
            && e.message.to_string().contains("--force-firmware-change"),
        "{e}"
    );
    // --allow-link-change does not cover it.
    let (f, r) = tiers_case(
        running,
        Request {
            allow_link_change: true,
            ..probe_req()
        },
    );
    refused_untouched(&f, &r.unwrap_err());
    let (f, r) = tiers_case(
        running,
        Request {
            force_firmware_change: true,
            ..probe_req()
        },
    );
    r.unwrap();
    assert!(
        f.log()
            .iter()
            .any(|l| l.starts_with("say warning: the CPU, board differ")
                && l.ends_with("going on (--force-firmware-change)")),
        "{:?}",
        f.log()
    );
}

/// A board running an image from before the split (every board once): its
/// hash cannot be compared, so the flash is refused before anything
/// beyond identify, and `--force-firmware-change` lets it through with a
/// warning (user decision 2026-12-10).
#[test]
fn an_old_format_running_image_needs_force_firmware_change() {
    let old = 0xffff_0000_0000_0077;
    let (f, r) = tiers_case(old, probe_req());
    let e = r.unwrap_err();
    refused_untouched(&f, &e);
    assert!(
        e.message
            .to_string()
            .contains("the board runs an image built by an older firmware")
            && e.message
                .to_string()
                .contains("--force-firmware-change once"),
        "{e}"
    );
    // --allow-link-change does not cover it.
    let (f, r) = tiers_case(
        old,
        Request {
            allow_link_change: true,
            ..probe_req()
        },
    );
    refused_untouched(&f, &r.unwrap_err());
    let (f, r) = tiers_case(
        old,
        Request {
            force_firmware_change: true,
            ..probe_req()
        },
    );
    r.unwrap();
    assert!(
        f.log().iter().any(|l| l
            .starts_with("say warning: the board runs an image built by an older firmware")
            && l.ends_with("going on (--force-firmware-change)")),
        "{:?}",
        f.log()
    );
}

/// A prebuilt ELF whose config hash differs from the config's: a note, it
/// is flashed, and the come-back check takes the ELF's hash.
#[test]
fn prebuilt_with_another_config_hash_comes_back_with_its_own() {
    use kiseki_board::build_word::LinkCode;
    let dir = std::env::temp_dir().join(format!("kiseki-flash-cfghash-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("img.elf");
    let config = word_hash("STM32G0B1RE", LinkCode::Usb, 1);
    let elf_hash = word_hash("STM32G0B1RE", LinkCode::Usb, 5);
    std::fs::write(
        &path,
        crate::image::tests::firmware_elf(0x0800_2000, &[3u8; 256], elf_hash),
    )
    .unwrap();
    let mut f = Fake::new("p-1");
    f.now
        .insert("/dev/ttyACM0".into(), ("p-1".into(), dev("p-1", config)));
    f.after
        .insert("/dev/ttyACM1".into(), ("p-1".into(), dev("p-1", elf_hash)));
    let t = Target {
        prebuilt: true,
        bridge: None,
        elf: path,
        build_hash: config,
        ..target("p-1")
    };
    let r = run(t.clone(), probe_req(), &mut f).unwrap();
    assert!(r.contains("ready as"), "{r}");
    assert!(
        f.log().iter().any(|l| l.starts_with("say note: ")),
        "{:?}",
        f.log()
    );
    // A staged image (`flash` without --device saved it with the plan's
    // hash) replaced by another config's before its write: refused, not a
    // note (K-735 review finding 6).
    let mut f = Fake::new("p-1");
    let e = run(
        t,
        Request {
            staged: true,
            ..probe_req()
        },
        &mut f,
    )
    .unwrap_err();
    assert!(
        e.message.to_string().contains("the file was replaced"),
        "{e}"
    );
    refused_untouched(&f, &e);
    assert!(f.log().is_empty(), "{:?}", f.log());
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- K-735: pre-check, and every device in one run ----

fn precheck_with(t: Target, r: Request, f: &mut Fake) -> Result<String, Failure> {
    kiseki_link::owner::private_lock_dir_for_tests();
    let p = plan(t, r)?;
    precheck(&p, f)
}

/// The pre-check makes every check of the flow up to the confirmation
/// (Identify, state, the probe and the UID read through it) and stops:
/// nothing asked, nothing written, no reset.
#[test]
fn precheck_checks_everything_before_the_question_and_writes_nothing() {
    let mut f = Fake::new("pc-1");
    f.interactive = true;
    let r = precheck_with(target("pc-1"), probe_req(), &mut f).unwrap();
    assert_eq!(r, "mcu: checks passed, nothing written");
    let log = f.log();
    for s in [
        "identify /dev/ttyACM0",
        "state /dev/ttyACM0",
        "capture probe-rs list",
        "capture probe-rs read",
    ] {
        assert!(log.iter().any(|l| l.starts_with(s)), "{s} in {log:?}");
    }
    assert!(!f.ran_tool(), "{log:?}");
    assert!(!log.iter().any(|l| l.starts_with("ask")), "{log:?}");
    // The same plan then flashes as before.
    let mut f = Fake::new("pc-1b");
    let r = run(target("pc-1b"), probe_req(), &mut f).unwrap();
    assert!(r.starts_with("Device is ready as 'pc-1b'"), "{r}");
}

/// Every refusal of the flow before its question is the pre-check's: a
/// moving board, an enabled driver, an unknown state with no terminal, a
/// board not found, the probe wired to another chip.
#[test]
fn precheck_refuses_what_the_flash_refuses() {
    let with_state = |id: &str, moving: Vec<u8>, enabled: Vec<u8>| {
        let mut f = Fake::new(id);
        f.now.get_mut("/dev/ttyACM0").unwrap().1.state = Ok(BoardState {
            uid_hash: Some(kiseki_proto::identity::uid_hash(&UID)),
            moving,
            enabled,
        });
        f
    };
    let mut f = with_state("pr-1", vec![1], vec![]);
    let e = precheck_with(target("pr-1"), probe_req(), &mut f).unwrap_err();
    assert!(e.message.to_string().contains("is moving"), "{e}");
    refused_untouched(&f, &e);
    let mut f = with_state("pr-2", vec![], vec![2]);
    let e = precheck_with(target("pr-2"), probe_req(), &mut f).unwrap_err();
    assert!(e.message.to_string().contains("--force-release"), "{e}");
    refused_untouched(&f, &e);
    let mut f = Fake::new("pr-3");
    f.now.get_mut("/dev/ttyACM0").unwrap().1.ident =
        Some(ident("pr-3", 0x015c_0944_0000_0077, 0xdead));
    let e = precheck_with(target("pr-3"), probe_req(), &mut f).unwrap_err();
    assert!(e.message.to_string().contains("state unknown"), "{e}");
    refused_untouched(&f, &e);
    let mut f = Fake::new("other");
    let e = precheck_with(target("pr-4"), probe_req(), &mut f).unwrap_err();
    assert!(
        e.message
            .to_string()
            .contains("no Kiseki USB device `pr-4`"),
        "{e}"
    );
    let mut f = Fake::new("pr-5");
    f.probe_uid = Some([9; 12]);
    let e = precheck_with(target("pr-5"), probe_req(), &mut f).unwrap_err();
    assert!(e.message.to_string().contains("not wired to mcu"), "{e}");
    refused_untouched(&f, &e);
    // A board named by --port that waits in a bootloader is not pre-checked.
    let mut t = target("pr-6");
    t.rp2040 = true;
    let e = precheck_with(
        t,
        Request {
            usb_path: Some("1-1.3".into()),
            ..Default::default()
        },
        &mut Fake::new("pr-6"),
    );
    assert!(e.is_err());
}

fn named(name: &str, link: LinkClass) -> FlashPlan {
    let mut t = target(name);
    t.device = Some(name.into());
    t.link = link;
    if link == LinkClass::Can {
        t.can_interface = Some("can0".into());
    }
    plan(t, Request::default()).unwrap()
}

thread_local! {
    static STEPS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static FAIL: RefCell<Option<String>> = const { RefCell::new(None) };
    /// The step during which the user interrupts the run (a signal
    /// counted while its tool ran).
    static INTR_AT: RefCell<Option<String>> = const { RefCell::new(None) };
    /// The signal was counted (read by [`Fake::interrupted`]).
    static INTR: Cell<bool> = const { Cell::new(false) };
}

fn step(what: &str, p: &FlashPlan, refuse: bool) -> Result<String, Failure> {
    let entry = format!("{what} {}", p.name());
    STEPS.with(|s| s.borrow_mut().push(entry.clone()));
    if INTR_AT.with(|f| f.borrow().as_deref() == Some(entry.as_str())) {
        INTR.with(|c| c.set(true));
    }
    if FAIL.with(|f| f.borrow().as_deref() == Some(entry.as_str())) {
        return Err(if refuse {
            Failure::refused(format!("{} refused", p.name()))
        } else {
            Failure::failed(format!("{} failed", p.name()))
        });
    }
    Ok(format!("{what} ok {}", p.name()))
}
fn check_step(p: &FlashPlan, _: &mut dyn Env) -> Result<String, Failure> {
    step("check", p, true)
}
fn write_step(p: &FlashPlan, _: &mut dyn Env) -> Result<String, Failure> {
    step("write", p, true)
}
fn write_step_failed(p: &FlashPlan, _: &mut dyn Env) -> Result<String, Failure> {
    step("write", p, false)
}

/// The board providing the CAN interface goes last: CAN devices, then the
/// others, then the bridge, each group in the config's order.
#[test]
fn flash_order_puts_the_can_bridge_last() {
    let mut main = named("main", LinkClass::Usb);
    main.target.bridge = Some("can0".into());
    let plans = [
        main,
        named("eddy", LinkClass::Usb),
        named("tool", LinkClass::Can),
        named("tool2", LinkClass::Can),
    ];
    assert_eq!(flash_order(&plans), vec![2, 3, 1, 0]);
}

/// A printer with a USB-CAN bridge, a CAN node and another USB board, each
/// with a backup request (in `dir`) and a restore request.
fn bridged(dir: &std::path::Path) -> Vec<FlashPlan> {
    let info = crate::katapult::sim::SimKatapult::skr(&[]).info;
    let pair = crate::tests_katapult::restore_pair(dir, info, &[0x5A; 128], |_| {});
    let spec = crate::restore::load(&pair).unwrap();
    let with = |mut p: FlashPlan| {
        let n = p.name();
        p.request.backup = crate::backup::test_request(dir, &n).backup;
        p.request.restore = Some(spec.clone());
        p
    };
    let mut main = named("main", LinkClass::Usb);
    main.target.bridge = Some("can0".into());
    vec![
        with(main),
        with(named("tool", LinkClass::Can)),
        with(named("eddy", LinkClass::Usb)),
    ]
}

/// The whole printer's backup and restore: in both directions the CAN
/// node first and the board providing its interface last; every device is
/// checked before the first is touched, so a refused check of the last
/// one (the bridge) leaves the others untouched.
#[test]
fn backup_and_restore_of_every_device_take_the_bridge_last() {
    let dir = crate::backup::test_dir("every-bridged");
    let plans: Vec<FlashPlan> = bridged(&dir)
        .into_iter()
        .map(|mut p| {
            p.request.yes = true;
            p
        })
        .collect();
    let order = [
        "check tool",
        "check eddy",
        "check main",
        "write tool",
        "write eddy",
        "write main",
    ];
    for restore in [false, true] {
        STEPS.with(|s| s.borrow_mut().clear());
        FAIL.with(|f| *f.borrow_mut() = None);
        let mut f = Fake::new("x");
        let r = if restore {
            super::every::restore_every_with(
                &plans,
                &["probe".into()],
                &mut f,
                check_step,
                write_step,
            )
        } else {
            super::every::backup_every_with(&plans, &mut f, check_step, write_step)
        };
        assert!(r.is_ok(), "{r:?}");
        assert_eq!(
            STEPS.with(|s| s.borrow().clone()),
            order,
            "restore {restore}"
        );
        // the bridge's check refused: nothing read or written
        STEPS.with(|s| s.borrow_mut().clear());
        FAIL.with(|f| *f.borrow_mut() = Some("check main".into()));
        let mut f = Fake::new("x");
        let e = if restore {
            super::every::restore_every_with(&plans, &[], &mut f, check_step, write_step)
        } else {
            super::every::backup_every_with(&plans, &mut f, check_step, write_step)
        }
        .unwrap_err();
        FAIL.with(|f| *f.borrow_mut() = None);
        let steps = STEPS.with(|s| s.borrow().clone());
        assert!(!steps.iter().any(|s| s.starts_with("write")), "{steps:?}");
        let m = e.message.to_string();
        let want = if restore {
            "not written: tool, eddy, main"
        } else {
            "not read: tool, eddy, main"
        };
        assert!(m.contains(want), "{m}");
    }
}

/// The restore of every device is confirmed once: without a terminal and
/// without --yes it is refused before any check; the backup of every
/// device asks once about existing files (refused the same way), and with
/// --yes overwrites them.
#[test]
fn every_device_is_confirmed_once() {
    let dir = crate::backup::test_dir("every-confirm");
    let plans = bridged(&dir);
    STEPS.with(|s| s.borrow_mut().clear());
    FAIL.with(|f| *f.borrow_mut() = None);
    let mut f = Fake::new("x");
    let e =
        super::every::restore_every_with(&plans, &[], &mut f, check_step, write_step).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message.to_string().contains("no terminal"),
        "{}",
        e.message
    );
    std::fs::write(dir.join("tool.bin"), b"old").unwrap();
    let e = super::every::backup_every_with(&plans, &mut f, check_step, write_step).unwrap_err();
    assert!(e.message.to_string().contains("tool.bin"), "{}", e.message);
    assert!(STEPS.with(|s| s.borrow().is_empty()));
    let yes: Vec<FlashPlan> = plans
        .into_iter()
        .map(|mut p| {
            p.request.yes = true;
            p
        })
        .collect();
    super::every::backup_every_with(&yes, &mut f, check_step, write_step).unwrap();
    assert!(
        yes.iter()
            .all(|p| p.request.backup.as_ref().unwrap().overwrite_approved.get())
    );
}

fn sequence_with(
    plans: &[FlashPlan],
    fail: Option<&str>,
    write: super::every::Step,
) -> (Result<Vec<String>, Failure>, Vec<String>) {
    sequence_interrupted(plans, fail, None, write)
}

/// [`sequence_with`], the run interrupted during step `intr`.
fn sequence_interrupted(
    plans: &[FlashPlan],
    fail: Option<&str>,
    intr: Option<&str>,
    write: super::every::Step,
) -> (Result<Vec<String>, Failure>, Vec<String>) {
    STEPS.with(|s| s.borrow_mut().clear());
    FAIL.with(|f| *f.borrow_mut() = fail.map(String::from));
    INTR_AT.with(|f| *f.borrow_mut() = intr.map(String::from));
    INTR.with(|c| c.set(false));
    let mut f = Fake::new("x");
    let r = super::every::sequence(plans, &mut f, check_step, write, &super::every::FLASH);
    INTR_AT.with(|f| *f.borrow_mut() = None);
    INTR.with(|c| c.set(false));
    (r, STEPS.with(|s| s.borrow().clone()))
}

/// A Ctrl-C counted during a pre-check (whose step still passed) stops the
/// run before the first write: nothing written, exit 2. One counted during
/// a write stops it before the next device: exit 1, written and not
/// started named (K-735 review findings 1 and 2).
#[test]
fn an_interrupt_stops_before_every_write_the_first_included() {
    let plans = [
        named("mcu", LinkClass::Usb),
        named("th", LinkClass::Can),
        named("eddy", LinkClass::Usb),
    ];
    let (r, steps) = sequence_interrupted(&plans, None, Some("check mcu"), write_step);
    assert_eq!(steps, ["check th", "check mcu", "check eddy"]);
    let e = r.unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert_eq!(e.nothing, Some("No device was written."));
    let m = e.message.to_string();
    assert!(
        m.contains("interrupted: th was not started") && m.contains("not written: th, mcu, eddy"),
        "{m}"
    );

    let (r, steps) = sequence_interrupted(&plans, None, Some("write th"), write_step);
    assert_eq!(steps[3..], ["write th"]);
    let e = r.unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert_eq!(e.nothing, None);
    let m = e.message.to_string();
    assert!(
        m.contains("interrupted: mcu was not started")
            && m.contains("written: th")
            && m.contains("not started: mcu, eddy"),
        "{m}"
    );
}

/// A pre-check whose probe UID read the user interrupted is refused, also
/// on a terminal (where the unchecked identity would otherwise become a
/// question at the write, and pass the pre-check).
#[test]
fn an_interrupted_precheck_is_refused() {
    let mut f = Fake::new("pi-1");
    f.interactive = true;
    f.interrupt_uid_read = true;
    let e = precheck_with(target("pi-1"), probe_req(), &mut f).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    // The pre-check's own refusal, or (K-776) the flow's before its
    // question: either names the interrupt.
    let m = e.message.to_string();
    assert!(m.starts_with("interrupted") && m.contains("mcu"), "{e}");
    refused_untouched(&f, &e);
    assert!(
        !f.log().iter().any(|l| l.starts_with("ask")),
        "{:?}",
        f.log()
    );
}

/// CAN devices first, then the rest, each group in the config's order.
#[test]
fn flash_order_puts_can_first() {
    let plans = [
        named("mcu", LinkClass::Usb),
        named("eddy", LinkClass::Usb),
        named("toolhead", LinkClass::Can),
    ];
    assert_eq!(flash_order(&plans), vec![2, 0, 1]);
}

/// Every device is checked before the first write; a failed check writes
/// nothing; a failed write stops the rest and names what was written.
#[test]
fn every_device_checked_first_then_written_in_order_stopping_at_a_failure() {
    let plans = [
        named("mcu", LinkClass::Usb),
        named("th", LinkClass::Can),
        named("eddy", LinkClass::Usb),
    ];
    let (r, steps) = sequence_with(&plans, None, write_step);
    assert_eq!(
        steps,
        [
            "check th",
            "check mcu",
            "check eddy",
            "write th",
            "write mcu",
            "write eddy"
        ]
    );
    assert_eq!(r.unwrap(), ["write ok th", "write ok mcu", "write ok eddy"]);

    // A pre-check refused: nothing written, exit 2.
    let (r, steps) = sequence_with(&plans, Some("check eddy"), write_step);
    assert_eq!(steps, ["check th", "check mcu", "check eddy"]);
    let e = r.unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert_eq!(e.nothing, Some("No device was written."));
    assert!(
        e.message.to_string().contains("not written: th, mcu, eddy"),
        "{e}"
    );

    // The first write refused: the rest not started, still exit 2.
    let (r, steps) = sequence_with(&plans, Some("write th"), write_step);
    assert_eq!(steps.last().map(String::as_str), Some("write th"));
    let e = r.unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert_eq!(e.nothing, Some("Nothing was touched."));
    assert!(
        e.message.to_string().contains("not started: mcu, eddy"),
        "{e}"
    );

    // A later write refused: the run changed a board, so exit 1, and the
    // message names what was written, what not.
    let (r, steps) = sequence_with(&plans, Some("write mcu"), write_step);
    assert_eq!(steps[3..], ["write th", "write mcu"]);
    let e = r.unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    assert_eq!(e.nothing, None);
    let m = e.message.to_string();
    assert!(
        m.contains("Nothing was touched (mcu).")
            && m.contains("written: th")
            && m.contains("not started: eddy"),
        "{m}"
    );
    // A later write failed: its own kind and message.
    let (r, _) = sequence_with(&plans, Some("write eddy"), write_step_failed);
    let e = r.unwrap_err();
    assert_eq!(e.kind, ExitKind::Failed);
    let m = e.message.to_string();
    assert!(
        m.contains("eddy failed") && m.contains("written: th, mcu"),
        "{m}"
    );
    assert!(!m.contains("not started"), "{m}");
}

/// A pre-check refusal whose help names a flag for one board (refused
/// without --device) says it needs --device NAME (K-735 review finding 4);
/// a flag named only in the text gets a help line of its own.
#[test]
fn a_precheck_help_naming_a_one_board_flag_says_device() {
    kiseki_link::owner::private_lock_dir_for_tests();
    let mut f = Fake::new("ob-1");
    f.probes
        .push_str("[1]: J-Link (J-Link) -- 1366:0101:000802 (J-Link)\n");
    let p = plan(target("ob-1"), probe_req()).unwrap();
    let e = super::every::sequence(&[p], &mut f, precheck, write_step, &super::every::FLASH)
        .unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert_eq!(e.nothing, Some("No device was written."));
    let help = e.message.help.join("\n");
    assert!(
        help.contains("with --probe VID:PID:SERIAL (--probe only with --device mcu)"),
        "{e}"
    );
    refused_untouched(&f, &e);

    let e = super::every::alone(Failure::refused("mcu: refused without --dead-board"), "mcu");
    assert_eq!(
        e.message.help,
        ["flash mcu alone: --dead-board only with --device mcu"]
    );
    let e = super::every::alone(
        Failure::refused(kiseki_term::Message::error("mcu is moving").help("let it finish")),
        "mcu",
    );
    assert_eq!(e.message.help, ["let it finish"]);
}

/// K-776: a Ctrl-C during the probe's UID read (counted, the read stopped)
/// with `--probe ... --yes` used to go on to the download and leave the
/// board halted; now the run stops before the question and the download,
/// nothing touched. On a terminal nothing is asked either.
#[test]
fn an_interrupt_during_the_uid_read_stops_before_the_write() {
    for interactive in [false, true] {
        let id = format!("k776-{interactive}");
        let mut f = Fake::new(&id);
        f.interactive = interactive;
        f.answer = true;
        f.interrupt_uid_read = true;
        let e = run(
            target(&id),
            Request {
                probe: Some("1366:0101:000801".into()),
                yes: true,
                ..probe_req()
            },
            &mut f,
        )
        .unwrap_err();
        assert!(
            e.message
                .to_string()
                .contains("interrupted: mcu was not reset and nothing was written"),
            "{e}"
        );
        assert_eq!(e.nothing, Some("Nothing was touched."));
        refused_untouched(&f, &e);
        assert!(
            !f.log().iter().any(|l| l.starts_with("ask")),
            "{:?}",
            f.log()
        );
    }
    // Without the interrupt the same run writes, as before.
    let mut f = Fake::new("k776-ok");
    let r = run(
        target("k776-ok"),
        Request {
            probe: Some("1366:0101:000801".into()),
            yes: true,
            ..probe_req()
        },
        &mut f,
    )
    .unwrap();
    assert!(r.starts_with("Device is ready as 'k776-ok'"), "{r}");
}

/// K-646: the Sovol Zero main board (STM32H750) has an SWD header, but
/// probe-rs knows the part's flash only up to 0x0802_0000: a probe-rs flash
/// of an image linked there is refused before anything is touched;
/// Katapult stays the method.
#[test]
fn probe_rs_is_refused_for_an_h750_image_past_its_flash_map() {
    let h750 = |app_start: u32| {
        let mut t = target("x");
        t.chip = "STM32H750VB".into();
        t.app_start = app_start;
        t
    };
    let e = plan(h750(0x0802_0000), probe_req()).unwrap_err();
    let m = e.message.to_string();
    assert!(
        m.contains("probe-rs on the STM32H750VB: the image starts at 0x08020000, outside the flash map probe-rs has")
            && m.contains("--flash-method katapult"),
        "{m}"
    );
    let e = plan(
        h750(0x0802_0000),
        Request {
            dead_board: true,
            ..probe_req()
        },
    )
    .unwrap_err();
    assert!(
        e.message
            .to_string()
            .contains("outside the flash map probe-rs has"),
        "{e}"
    );
    // Katapult (the board's bootloader) is still planned.
    let p = plan(h750(0x0802_0000), Request::default()).unwrap();
    assert_eq!(p.method, Method::Katapult);
    // An image inside the map probe-rs has would be written.
    assert_eq!(
        plan(h750(0x0800_0000), probe_req()).unwrap().method,
        Method::ProbeRs
    );
    // The H743, the same die, is not limited: probe-rs knows its 2 MiB.
    let mut h743 = h750(0x0802_0000);
    h743.chip = "STM32H743VI".into();
    assert_eq!(plan(h743, probe_req()).unwrap().method, Method::ProbeRs);
}

/// An STM32H750 image built without a bootloader starts at 0x08000000,
/// inside the flash probe-rs knows, but one longer than 128 KiB ends past
/// it: refused once its bytes are read, before the board is opened or
/// probe-rs runs, for a flash and for `debug-run` (quickfix review
/// finding 5). One that ends inside the map goes on.
#[test]
fn probe_rs_is_refused_for_an_h750_image_ending_past_its_flash_map() {
    let dir = std::env::temp_dir().join(format!("kiseki-flash-h750-end-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let h750 = |name: &str, len: usize| {
        let path = dir.join(name);
        std::fs::write(
            &path,
            crate::image::tests::firmware_elf(0x0800_0000, &vec![3u8; len], HASH),
        )
        .unwrap();
        Target {
            chip: "STM32H750VB".into(),
            bootloader: "none".into(),
            app_start: 0x0800_0000,
            flash_end: 0x0810_0000,
            elf: path,
            ..target("a")
        }
    };
    let big = h750("big.elf", 130 * 1024);
    for req in [
        probe_req(),
        Request {
            run: true,
            ..Default::default()
        },
    ] {
        let mut f = Fake::new("a");
        let e = run(big.clone(), req.clone(), &mut f).unwrap_err();
        assert_eq!(e.kind, ExitKind::Refused, "{e}");
        let m = e.message.to_string();
        assert!(
            m.contains("the image ends at 0x08020800, past the flash map probe-rs has"),
            "{m}"
        );
        assert!(f.log().is_empty(), "{:?}", f.log());
    }
    // Exactly 128 KiB ends at the map's end: not refused for the map.
    let mut f = Fake::new("a");
    let r = run(h750("fits.elf", 128 * 1024), probe_req(), &mut f);
    if let Err(e) = &r {
        assert!(!e.message.to_string().contains("past the flash map"), "{e}");
    }
    assert!(!f.log().is_empty(), "the flow went on to the board");
    let _ = std::fs::remove_dir_all(&dir);
}
