// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Shared scaffolding of the Katapult pty tests: a private by-id, sysfs and
//! `/dev` tree, simulated boards and a simulated Katapult on ptys.
#![allow(dead_code)]

use kiseki_flash::katapult::sim::SimKatapult;
use kiseki_flash::{LinkClass, Request, SystemEnv, Target, flash, plan};
use kiseki_link::owner::{self, IdentityRoots};
use kiseki_sim::{PtySim, SimConfig, SimResources, spawn_pty};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const NEW: u64 = 0x015c_0944_0000_0001;
pub const OLD: u64 = 0x015c_0944_0000_0002;
pub const START: u32 = 0x0800_2000;

/// When non-zero: the simulated Katapult raises SIGINT in this process
/// once it has received this many bytes (the interrupt test).
pub static RAISE_SIGINT_AFTER: AtomicUsize = AtomicUsize::new(0);

/// The roots are process-wide: one test at a time.
static SERIAL: Mutex<()> = Mutex::new(());

pub fn lock() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn image() -> Vec<u8> {
    (0..2500u32).map(|i| (i * 31 % 253) as u8).collect()
}

/// A minimal 32-bit little-endian ARM ELF with one `PT_LOAD` segment.
pub fn elf(addr: u32, bytes: &[u8]) -> Vec<u8> {
    let mut e = vec![0u8; 84];
    e[0..4].copy_from_slice(b"\x7fELF");
    e[4] = 1;
    e[5] = 1;
    e[6] = 1;
    e[16..18].copy_from_slice(&2u16.to_le_bytes());
    e[18..20].copy_from_slice(&40u16.to_le_bytes());
    e[28..32].copy_from_slice(&52u32.to_le_bytes());
    e[42..44].copy_from_slice(&32u16.to_le_bytes());
    e[44..46].copy_from_slice(&1u16.to_le_bytes());
    for (o, v) in [
        (0, 1u32),
        (4, 84),
        (8, addr),
        (12, addr),
        (16, bytes.len() as u32),
        (20, bytes.len() as u32),
    ] {
        e[52 + o..56 + o].copy_from_slice(&v.to_le_bytes());
    }
    e.extend_from_slice(bytes);
    e
}

pub struct Bench {
    pub dir: PathBuf,
    pub by_id: PathBuf,
    pub sys: PathBuf,
    pub dev: PathBuf,
    /// The application's by-id name (`-if00`; `-if01` for a CAN bridge
    /// image, [`Bench::bridge_image`]).
    pub tty: String,
    /// The application's USB VID:PID (bridge images present 1d50:606f).
    pub app_id: String,
}

fn rdev(path: &str) -> (u64, u64) {
    let r = std::fs::metadata(path).unwrap().rdev();
    (
        ((r >> 8) & 0xfff) | ((r >> 32) & !0xfff),
        (r & 0xff) | ((r >> 12) & !0xff),
    )
}

pub fn board_sim(id: &str, hash: u64) -> PtySim {
    spawn_pty(SimConfig {
        device_id: kiseki_proto::DeviceId::new(id).unwrap(),
        unique_id: b"kiseki-uid-1".to_vec(),
        resources: SimResources {
            board_hash: hash,
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap()
}

/// What the watcher saw.
#[derive(Debug, Default)]
pub struct Outcome {
    /// The board entered its bootloader.
    pub entered: bool,
    /// Katapult's application area (first `image().len()` bytes), if it ran.
    pub flash: Option<Vec<u8>>,
    pub completed: bool,
    /// Bytes Katapult received.
    pub received: usize,
}

pub struct Watch {
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<Outcome>>,
}

impl Watch {
    pub fn finish(mut self) -> Outcome {
        self.stop.store(true, Ordering::SeqCst);
        self.join.take().unwrap().join().unwrap()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// A simulated Katapult on a pty; returns the slave path, the shared
/// device and the received-byte count. Serves until `stop` or COMPLETE
/// (then `done` is set).
fn katapult_pty(
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    received: Arc<AtomicUsize>,
    dev: Arc<Mutex<SimKatapult>>,
) -> (String, std::thread::JoinHandle<()>) {
    use serialport::SerialPort as _;
    use std::io::{Read, Write};
    let (mut master, slave) = serialport::TTYPort::pair().unwrap();
    let path = slave.name().unwrap();
    master.set_timeout(Duration::from_millis(5)).unwrap();
    let j = std::thread::spawn(move || {
        let _slave = slave;
        let mut buf = [0u8; 512];
        // Serves until stopped: after COMPLETE the master stays open so the
        // last reply is not lost with the pty.
        while !stop.load(Ordering::SeqCst) {
            match master.read(&mut buf) {
                Ok(n) if n > 0 => {
                    let total = received.fetch_add(n, Ordering::SeqCst) + n;
                    let k = RAISE_SIGINT_AFTER.load(Ordering::SeqCst);
                    if k != 0 && total >= k {
                        RAISE_SIGINT_AFTER.store(0, Ordering::SeqCst);
                        nix::sys::signal::raise(nix::sys::signal::Signal::SIGINT).unwrap();
                        // Hold the reply until the flash's signal thread has
                        // counted the signal (bounded): the transfer then
                        // stops before its next block whatever the load,
                        // instead of racing the counting thread.
                        let t0 = Instant::now();
                        while !kiseki_flash::env::interrupt::install()
                            .is_some_and(kiseki_flash::env::interrupt::Interrupts::ever)
                        {
                            assert!(
                                t0.elapsed() < Duration::from_secs(20),
                                "the SIGINT was never counted"
                            );
                            std::thread::yield_now();
                        }
                    }
                    let mut d = dev.lock().unwrap();
                    let out = d.feed(&buf[..n]);
                    if !out.is_empty() {
                        master.write_all(&out).unwrap();
                    }
                    if d.completed {
                        done.store(true, Ordering::SeqCst);
                    }
                }
                _ => {}
            }
        }
    });
    (path, j)
}

impl Bench {
    pub fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("kiseki-flash-kat-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let b = Bench {
            by_id: dir.join("by-id"),
            sys: dir.join("sys"),
            dev: dir.join("dev"),
            dir,
            tty: "usb-Kiseki_Kiseki_device_skr-if00".into(),
            app_id: "1209:4b53".into(),
        };
        for d in [&b.by_id, &b.sys, &b.dev] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::create_dir_all(b.sys.join("dev/char")).unwrap();
        std::fs::create_dir_all(b.sys.join("class/tty")).unwrap();
        std::fs::write(b.dir.join("fw.elf"), elf(START, &image())).unwrap();
        owner::private_lock_dir_for_tests();
        owner::set_identity_roots(Some(IdentityRoots {
            sys: b.sys.clone(),
            by_id: b.by_id.clone(),
        }));
        b
    }

    /// The board runs a CAN bridge image: its tty is interface 1 and it
    /// presents the gs_usb VID:PID.
    pub fn bridge_image(mut self) -> Self {
        self.tty = "usb-Kiseki_Kiseki_device_skr-if01".into();
        self.app_id = "1d50:606f".into();
        self
    }

    /// Register a pty as tty `name` of the USB device on `usb` with `id`
    /// (`vid:pid`); returns its node under the private `/dev`.
    pub fn register(&self, name: &str, slave: &str, usb: &str, id: &str) -> PathBuf {
        register(&self.sys, &self.dev, name, slave, usb, id)
    }

    pub fn env(&self) -> SystemEnv {
        let mut e = SystemEnv::new(kiseki_time::Clock::real());
        e.interactive = Some(false);
        e.dev_root = self.dev.clone();
        e
    }

    pub fn target(&self) -> Target {
        Target {
            device: Some("mcu".into()),
            id: Some("skr".into()),
            previous_id: None,
            chip_suffix: false,
            config_path: None,
            link: LinkClass::Usb,
            board: "btt-skr-mini-e3-v3.0".into(),
            chip: "STM32G0B1RE".into(),
            rp2040: false,
            bootloader: "katapult".into(),
            elf: self.dir.join("fw.elf"),
            build_hash: NEW,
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

    pub fn run(&self, r: Request) -> Result<String, kiseki_flash::Failure> {
        let mut p = plan(self.target(), r)?;
        p.timeouts.come_back = Duration::from_secs(5);
        p.timeouts.bootloader = Duration::from_secs(5);
        flash(&p, &mut self.env())
    }

    /// A Kiseki board `skr` on USB `board_usb`; on its bootloader entry a
    /// Katapult appears on `kat_usb`; after COMPLETE the board comes back
    /// with [`NEW`] on `board_usb`.
    pub fn board_then_katapult(&self, board_usb: &str, kat_usb: &str) -> Watch {
        self.board_then_katapult_with(board_usb, kat_usb, false)
    }

    pub fn board_then_katapult_with(&self, board_usb: &str, kat_usb: &str, enabled: bool) -> Watch {
        let old = board_sim("skr", OLD);
        if enabled {
            let l = kiseki_link::serial::SerialLink::open(&old.path).unwrap();
            let mut c = kiseki_host::Client::new(l);
            c.identify().unwrap();
            kiseki_host::tmc2209::setup_all(
                &mut c,
                &kiseki_host::tmc2209::Settings::new(0.11, 0.5),
            )
            .unwrap();
            c.enable_motor(0, true).unwrap();
        }
        self.register("ttyACM0", &old.path, board_usb, &self.app_id);
        let link = self.by_id.join(&self.tty);
        std::os::unix::fs::symlink(&old.path, &link).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let (sys, dev, by_id) = (self.sys.clone(), self.dev.clone(), self.by_id.clone());
        let (board_usb, kat_usb) = (board_usb.to_string(), kat_usb.to_string());
        let (tty, app_id) = (self.tty.clone(), self.app_id.clone());
        let st = stop.clone();
        let join = std::thread::spawn(move || {
            let mut out = Outcome::default();
            let end = Instant::now() + Duration::from_secs(20);
            while !old.handle.is_finished() {
                if st.load(Ordering::SeqCst) || Instant::now() > end {
                    return out;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            out.entered = true;
            // The board leaves USB...
            let _ = std::fs::remove_file(&link);
            let _ = std::fs::remove_file(sys.join("class/tty/ttyACM0"));
            let _ = std::fs::remove_file(dev.join("ttyACM0"));
            drop(old);
            // ... and comes back as Katapult.
            let done = Arc::new(AtomicBool::new(false));
            let received = Arc::new(AtomicUsize::new(0));
            let kat = Arc::new(Mutex::new(SimKatapult::skr(&[0x11; 4096])));
            let (kpath, kj) = katapult_pty(st.clone(), done.clone(), received.clone(), kat.clone());
            register(&sys, &dev, "ttyACM1", &kpath, &kat_usb, "1d50:6177");
            while !done.load(Ordering::SeqCst) && !st.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            let completed = done.load(Ordering::SeqCst);
            {
                let k = kat.lock().unwrap();
                out.received = received.load(Ordering::SeqCst);
                out.completed = k.completed;
                if out.received > 0 {
                    out.flash = Some(k.image(image().len()).to_vec());
                }
            }
            let _ = std::fs::remove_file(sys.join("class/tty/ttyACM1"));
            let _ = std::fs::remove_file(dev.join("ttyACM1"));
            if !completed {
                kj.join().unwrap();
                return out;
            }
            // The new image starts.
            let new = board_sim("skr", NEW);
            register(&sys, &dev, "ttyACM2", &new.path, &board_usb, &app_id);
            std::os::unix::fs::symlink(&new.path, by_id.join(&tty)).unwrap();
            while !st.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            drop(new);
            kj.join().unwrap();
            out
        });
        Watch {
            stop,
            join: Some(join),
        }
    }

    /// A Katapult waiting on `usb` (no Kiseki image); after COMPLETE the
    /// board comes up as `skr` with [`NEW`]. Returns its node.
    pub fn katapult_only(&self, usb: &str) -> (PathBuf, Watch) {
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let received = Arc::new(AtomicUsize::new(0));
        let kat = Arc::new(Mutex::new(SimKatapult::skr(&[])));
        let (kpath, kj) = katapult_pty(stop.clone(), done.clone(), received.clone(), kat.clone());
        let node = self.register("ttyACM1", &kpath, usb, "1d50:6177");
        let (sys, dev, by_id, usb) = (
            self.sys.clone(),
            self.dev.clone(),
            self.by_id.clone(),
            usb.to_string(),
        );
        let (tty, app_id) = (self.tty.clone(), self.app_id.clone());
        let st = stop.clone();
        let join = std::thread::spawn(move || {
            let mut out = Outcome::default();
            while !done.load(Ordering::SeqCst) && !st.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            let completed = done.load(Ordering::SeqCst);
            {
                let k = kat.lock().unwrap();
                out.received = received.load(Ordering::SeqCst);
                out.completed = k.completed;
                if out.received > 0 {
                    out.flash = Some(k.image(image().len()).to_vec());
                }
            }
            let _ = std::fs::remove_file(sys.join("class/tty/ttyACM1"));
            let _ = std::fs::remove_file(dev.join("ttyACM1"));
            if !completed {
                kj.join().unwrap();
                return out;
            }
            let new = board_sim("skr", NEW);
            register(&sys, &dev, "ttyACM2", &new.path, &usb, &app_id);
            std::os::unix::fs::symlink(&new.path, by_id.join(&tty)).unwrap();
            while !st.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            drop(new);
            kj.join().unwrap();
            out
        });
        (
            node,
            Watch {
                stop,
                join: Some(join),
            },
        )
    }
}

fn register(sys: &Path, dev: &Path, name: &str, slave: &str, usb: &str, id: &str) -> PathBuf {
    let (vid, pid) = id.split_once(':').unwrap();
    let usbdir = sys.join("devices/usb1").join(usb);
    let tty = usbdir.join(format!("{usb}:1.0/tty/{name}"));
    std::fs::create_dir_all(&tty).unwrap();
    std::fs::write(usbdir.join("idVendor"), format!("{vid}\n")).unwrap();
    std::fs::write(usbdir.join("idProduct"), format!("{pid}\n")).unwrap();
    let (ma, mi) = rdev(slave);
    let ch = sys.join(format!("dev/char/{ma}:{mi}"));
    let _ = std::fs::remove_file(&ch);
    std::os::unix::fs::symlink(&tty, &ch).unwrap();
    let cl = sys.join("class/tty").join(name);
    let _ = std::fs::remove_file(&cl);
    std::os::unix::fs::symlink(&tty, &cl).unwrap();
    let node = dev.join(name);
    let _ = std::fs::remove_file(&node);
    std::os::unix::fs::symlink(slave, &node).unwrap();
    node
}

impl Drop for Bench {
    fn drop(&mut self) {
        owner::set_identity_roots(None);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
