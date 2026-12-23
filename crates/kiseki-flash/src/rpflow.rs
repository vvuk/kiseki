// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `rp2040-rom` method (flash slice 3): after the common checks of
//! `flow.rs`, ask the running image to reboot into the RP2040's ROM USB
//! bootloader, wait for the boot device (`2e8a:0003`) on the USB port path
//! the board was on, write and verify over PICOBOOT, reboot into the
//! application, then the come-back check of slice 1. A board already in
//! its ROM bootloader is written only when named: by `--usb-path`, or by
//! its boot drive mounted by the user (`--uf2-dir`).

use crate::env::{EnterError, Env};
use crate::flow::{Pre, come_back};
use crate::katflow::confirm_reset;
use crate::picoboot::usb::{BootDevice, ROM_USB_ID, permission_help};
use crate::picoboot::{Picoboot, Stage, WriteError, write_image};
use crate::{ExitKind, Failure, FlashPlan, flow};
use kiseki_term::Message;
use kiseki_uf2::Page;
use std::path::Path;

/// What is written: the flash pages and the UF2 file holding the same.
pub(crate) struct RpImage {
    pages: Vec<Page>,
    uf2: Vec<u8>,
    sectors: usize,
}

fn in_bootloader(m: impl Into<Message>) -> Failure {
    Failure {
        kind: ExitKind::InBootloader,
        message: Box::new(m.into()),
        nothing: None,
    }
}

/// The image's flash pages, checked against the board file's flash before
/// anything is touched.
/// `elf`: the image file's bytes, read once by [`crate::flash`].
pub(crate) fn load(p: &FlashPlan, elf: &[u8]) -> Result<RpImage, Failure> {
    let t = &p.target;
    let refuse = |e: String| Failure::refused(format!("{}: {e}", t.elf.display()));
    let pages = kiseki_uf2::rp2040_pages(elf).map_err(refuse)?;
    let sectors = crate::picoboot::client::sectors(&pages, t.flash_end)
        .map_err(refuse)?
        .len();
    let (uf2, _) = kiseki_uf2::rp2040_uf2(elf).map_err(refuse)?;
    Ok(RpImage {
        pages,
        uf2,
        sectors,
    })
}

/// The recovery for a board left in its ROM bootloader: a line of its own
/// at the end of a failure.
fn recover(usb: &str) -> String {
    format!(
        "recover: the ROM bootloader cannot be damaged and the board waits in it: run again with --usb-path {usb} \
         (hold BOOT while plugging it in if it was reset since)"
    )
}

/// A board named by `--usb-path` or `--uf2-dir` has an identity that
/// cannot be checked: the notice says what was and was not verified, then
/// the shared rule (`confirm.rs`) decides: the naming flag with `--yes`
/// answers it, a terminal is asked, otherwise refused before anything is
/// touched.
fn confirm_unchecked(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    what: &str,
    checked: &str,
) -> Result<(), Failure> {
    env.gap();
    env.notice(&format!("Erasing and writing whichever RP2040 is {what}"));
    env.notice(&format!("Identity not checked: only {checked}"));
    unchecked_rule(p, env, name, &format!("only {checked} was checked"))
}

/// The shared rule with this method's naming flag.
fn unchecked_rule(p: &FlashPlan, env: &mut dyn Env, name: &str, q: &str) -> Result<(), Failure> {
    let (named, naming) = match (&p.request.uf2_dir, &p.request.usb_path) {
        (Some(_), _) => (true, "--uf2-dir"),
        (None, Some(_)) => (true, "--usb-path"),
        (None, None) => (false, "--usb-path"),
    };
    crate::confirm::ask(env, p.request.yes, named, naming, name, q)
}

/// The method's part after the common checks: the board runs Kiseki on
/// `pre.path`.
pub(crate) fn run(
    p: &FlashPlan,
    env: &mut dyn Env,
    pre: Pre,
    img: &RpImage,
) -> Result<String, Failure> {
    let Pre {
        name,
        path,
        usb_before,
        answered_id,
        new_id,
        confirm: reasons,
        check,
        ..
    } = pre;
    let Some(path) = path else {
        return Err(Failure::refused(
            Message::error(format!(
                "{name} was not found on its link: the ROM bootloader is reached through the running image"
            ))
            .help("a board already in its ROM bootloader (BOOT held at plug-in) is named with --usb-path"),
        ));
    };
    let shown = path.display().to_string();
    let Some(usb) = usb_before else {
        return Err(Failure::refused(
            Message::error(format!(
                "{name} on {shown}: no USB port path in sysfs, so the boot device could not be matched to this board"
            ))
            .help("hold BOOT while plugging it in and name it with --usb-path"),
        ));
    };
    if check {
        crate::katflow::unconfirmable(env, &name, &reasons)?;
        return Ok(crate::flow::prechecked(&name));
    }
    // Before the notice that says the reset is about to happen (K-776).
    crate::flow::stop_if_interrupted(env, &name)?;
    env.gap();
    env.notice(&format!(
        "Rebooting into the RP2040 ROM to write {} pages in {} sectors",
        img.pages.len(),
        img.sectors
    ));
    confirm_reset(p, env, &name, &reasons)?;

    env.hold_interrupts(true);
    let r = (|| {
        let mut s = env
            .open(&shown)
            .map_err(|e| Failure::refused(format!("{name}: {e}")))?;
        match s.enter_bootloader() {
            Ok(kiseki_proto::BootloaderKind::RomUsb | kiseki_proto::BootloaderKind::Simulated) => {
                env.gap();
                env.line("Rebooting into the ROM bootloader");
            }
            Ok(k) => {
                return Err(Failure::refused_written(format!(
                    "{name} runs an image built for bootloader {k:?}, not the RP2040 ROM: it would not reboot into it"
                )));
            }
            Err(e @ EnterError::Refused(_)) => {
                return Err(Failure::refused_written(format!(
                    "{name} refused to enter its bootloader ({e})"
                )));
            }
            Err(EnterError::NotUnderstood(e)) => {
                return Err(Failure::refused_written(
                    Message::error(format!(
                        "{name} does not know the bootloader request ({e}): its image is older than the request (2026-12-03)"
                    ))
                    .help(format!(
                        "hold BOOT while plugging it in, then run again with --usb-path {usb}"
                    )),
                ));
            }
            Err(EnterError::NoReply(e)) => {
                env.gap();
                env.notice(&format!(
                    "No reply to the bootloader request ({e}); it may be rebooting"
                ));
            }
        }
        drop(s);
        let dev = wait_for_rom(p, env, &name, &usb)?;
        write_rom(p, env, &name, &dev, img)?;
        come_back(p, env, &name, &new_id, Some(&usb), answered_id.as_deref())
    })();
    env.hold_interrupts(false);
    r
}

/// Poll for exactly one boot device on `usb`.
fn wait_for_rom(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    usb: &str,
) -> Result<BootDevice, Failure> {
    let clock = env.clock();
    let end = clock.now() + p.timeouts.bootloader;
    loop {
        let all = env.rp_boot_devices();
        let here: Vec<&BootDevice> = all.iter().filter(|d| d.usb_path == usb).collect();
        match here.as_slice() {
            [d] => {
                env.line(&format!(
                    "RP2040 boot device on USB {usb} (serial {})",
                    if d.serial.is_empty() { "?" } else { &d.serial }
                ));
                return Ok((*d).clone());
            }
            [] => {}
            many => {
                return Err(in_bootloader(
                    Message::error(format!(
                        "{} RP2040 boot devices on USB {usb}, where {name} was: written to none of them",
                        many.len()
                    ))
                    .detail(recover(usb)),
                ));
            }
        }
        if env.interrupted() {
            return Err(Failure::failed(
                Message::error(format!(
                    "interrupted while waiting for {name}'s boot device: nothing was written"
                ))
                .detail("its old image is intact: unplug and replug it to start it")
                .detail(recover(usb)),
            ));
        }
        if clock.now() >= end {
            let seen: Vec<String> = all.iter().map(|d| format!("USB {}", d.usb_path)).collect();
            return Err(Failure::failed(
                Message::error(format!(
                    "no RP2040 boot device appeared on USB {usb}, where {name} was, within {} s: nothing was written",
                    p.timeouts.bootloader.as_secs()
                ))
                .detail(format!("{name} is probably running its old image"))
                .help("check `ks-device devices`")
                .list("RP2040 boot devices", seen),
            ));
        }
        clock.sleep(p.timeouts.poll);
    }
}

/// Open the boot device, write and verify every page, reboot.
fn write_rom(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    dev: &BootDevice,
    img: &RpImage,
) -> Result<(), Failure> {
    let usb = dev.usb_path.as_str();
    // The node can exist before udev has given this user access: look again
    // for a moment before blaming the rule (ksk-betq).
    let rescanned;
    let dev = if dev.accessible {
        dev
    } else {
        let clock = env.clock();
        let end = clock.now() + crate::env::OPEN_RETRY;
        loop {
            let now = env.rp_boot_devices().into_iter().find(|d| {
                d.usb_path == dev.usb_path && d.bus == dev.bus && d.address == dev.address
            });
            match now {
                Some(d) if d.accessible => {
                    rescanned = d;
                    break &rescanned;
                }
                _ if clock.now() >= end || env.interrupted() => break dev,
                _ => clock.sleep(std::time::Duration::from_millis(100)),
            }
        }
    };
    if !dev.accessible {
        return Err(in_bootloader(
            Message::error(format!("{name}: {}", permission_help(dev)))
                .detail("nothing was written; the board waits in its ROM bootloader, its old image intact")
                .detail(recover(usb)),
        ));
    }
    let port = crate::env::retry_open(
        env,
        |env| {
            env.rp_boot_devices().iter().any(|d| {
                d.usb_path == dev.usb_path && d.bus == dev.bus && d.address == dev.address
            })
        },
        |env| env.open_picoboot(dev),
    )
    .map_err(|e| {
        let help = if e.contains("ermission denied") {
            format!(" {}", permission_help(dev))
        } else {
            String::new()
        };
        in_bootloader(
            Message::error(format!("{name}: {e}{help}"))
                .detail("nothing was written; the board waits in its ROM bootloader, its old image intact")
                .detail(recover(usb)),
        )
    })?;
    env.gap();
    env.line(&format!(
        "writing {} pages ({} sectors), then reading every page back:",
        img.pages.len(),
        img.sectors
    ));
    let mut c = Picoboot::new(port);
    let r = {
        let e: &dyn Env = env;
        write_image(
            &mut c,
            &img.pages,
            p.target.flash_end,
            &mut || e.interrupted(),
            &mut |ph, d, t| e.progress(ph, d, t),
        )
    };
    match r {
        Ok(()) => {}
        Err(WriteError::Layout(e)) => {
            return Err(Failure::refused(format!("{name}: {e}")));
        }
        Err(WriteError::Interrupted(Stage::Before) | WriteError::Command(Stage::Before, _)) => {
            let why = match &r {
                Err(WriteError::Command(_, e)) => format!("{e}"),
                _ => "interrupted".into(),
            };
            return Err(in_bootloader(
                Message::error(format!("{name}: stopped before the first erase ({why})"))
                    .detail("nothing was written, its old image is intact and the board waits in its ROM bootloader")
                    .detail(recover(usb)),
            ));
        }
        Err(e) => {
            let what = match &e {
                WriteError::Interrupted(Stage::Writing { done, total }) => {
                    format!(
                        "interrupted after {done} of {total} sectors: a PARTIAL image is in flash"
                    )
                }
                WriteError::Command(Stage::Writing { done, total }, e) => {
                    format!(
                        "{e} at sector {} of {total}: a PARTIAL image is in flash",
                        done + 1
                    )
                }
                WriteError::Interrupted(_) => {
                    "interrupted during the read-back: the image is written but not verified".into()
                }
                WriteError::Command(_, e) => {
                    format!("the read-back failed ({e}): the image is written but not verified")
                }
                WriteError::Mismatch { addr } => {
                    format!(
                        "VERIFY FAILED: the page at {addr:#010x} reads back different from the image"
                    )
                }
                WriteError::Layout(_) => unreachable!("handled above"),
            };
            return Err(in_bootloader(
                Message::error(format!("{name}: {what}"))
                    .detail("it was not rebooted")
                    .detail(recover(usb)),
            ));
        }
    }
    env.gap();
    env.line(&format!("Done: verified {} pages", img.pages.len()));
    if let Err(e) = c.reboot(500) {
        // The ROM may reboot before its acknowledgement arrives; the
        // come-back check decides.
        env.notice(&format!(
            "REBOOT not acknowledged ({e}); the come-back check decides"
        ));
    }
    Ok(())
}

/// A board already in its ROM bootloader on the USB port path the user
/// named (`--usb-path`): nothing Kiseki is sent, which board this is can
/// not be checked before the write; the come-back check names it after.
pub(crate) fn already_in(
    p: &FlashPlan,
    env: &mut dyn Env,
    img: &RpImage,
    usb: &str,
) -> Result<String, Failure> {
    let name = p.name();
    let Some(new_id) = p.new_id.clone() else {
        return Err(Failure::refused(format!(
            "{name}: the image has no device id: nothing could be checked after the flash"
        )));
    };
    let all = env.rp_boot_devices();
    let here: Vec<&BootDevice> = all.iter().filter(|d| d.usb_path == usb).collect();
    let dev = match here.as_slice() {
        [d] => (*d).clone(),
        [] => {
            let seen: Vec<String> = all.iter().map(|d| format!("USB {}", d.usb_path)).collect();
            return Err(Failure::refused(
                Message::error(format!("--usb-path {usb}: no RP2040 boot device there"))
                    .help("hold BOOT while plugging the board in; `ls /sys/bus/usb/devices` names the port paths")
                    .list("RP2040 boot devices", seen),
            ));
        }
        many => {
            return Err(Failure::refused(format!(
                "--usb-path {usb}: {} boot devices there",
                many.len()
            )));
        }
    };
    env.heading(&name, &format!("USB {usb}"));
    env.notice(&format!(
        "Found RP2040 in its ROM bootloader; it must come back as `{new_id}`"
    ));
    confirm_unchecked(
        p,
        env,
        &name,
        &format!("in BOOTSEL on USB {usb}"),
        &format!(
            "the USB id {}:{} and the port path {usb}",
            ROM_USB_ID.0, ROM_USB_ID.1
        ),
    )?;
    env.hold_interrupts(true);
    let r = (|| {
        write_rom(p, env, &name, &dev, img)?;
        come_back(p, env, &name, &new_id, Some(usb), None)
    })();
    env.hold_interrupts(false);
    r
}

/// The fallback: the boot drive the user mounted at `dir`.
pub(crate) fn uf2_dir(
    p: &FlashPlan,
    env: &mut dyn Env,
    img: &RpImage,
    dir: &Path,
) -> Result<String, Failure> {
    let name = p.name();
    let Some(new_id) = p.new_id.clone() else {
        return Err(Failure::refused(format!(
            "{name}: the image has no device id: nothing could be checked after the flash"
        )));
    };
    let shown = dir.display();
    let (info, mounted) = env
        .uf2_drive(dir)
        .map_err(|e| Failure::refused(format!("--uf2-dir: {e}")))?;
    if !crate::usb::names_rp2040(&info) {
        return Err(Failure::refused(format!(
            "--uf2-dir {shown}: not an RP2040 boot drive (its INFO_UF2.TXT has no line `{}`)",
            crate::usb::RP2040_BOARD_ID
        )));
    }
    let usb = match (&mounted, &p.request.usb_path) {
        (Some(m), Some(u)) if m != u => {
            return Err(Failure::refused(format!(
                "--uf2-dir {shown} is the drive of the device on USB {m}, not on USB {u} (--usb-path)"
            )));
        }
        (Some(m), _) => {
            env.heading(&name, &shown.to_string());
            env.notice(&format!(
                "Boot drive of the RP2040 on USB {m}; it must come back as `{new_id}`"
            ));
            confirm_unchecked(
                p,
                env,
                &name,
                &format!("behind the drive {shown} (USB {m})"),
                &format!(
                    "INFO_UF2.TXT (an RP2040 boot drive) and that the drive is on USB port {m}"
                ),
            )?;
            Some(m.clone())
        }
        (None, _) => {
            // Unverified: the notice says so; the shared rule decides.
            env.heading(&name, &shown.to_string());
            env.notice(&format!(
                "An RP2040 boot drive; it must come back as `{new_id}`"
            ));
            env.gap();
            env.notice("Writing image directly");
            env.notice("Identity not checked: no USB device in sysfs for this mount, so which board the drive \
                 belongs to is UNVERIFIED",
            );
            unchecked_rule(
                p,
                env,
                &name,
                &format!("the drive {shown} could not be matched to a board"),
            )?;
            p.request.usb_path.clone()
        }
    };
    env.hold_interrupts(true);
    let r = (|| {
        env.gap();
        env.line(&format!(
            "writing kiseki.uf2 ({} bytes, {} pages) to {shown}",
            img.uf2.len(),
            img.pages.len()
        ));
        let late = match env.write_uf2(dir, &img.uf2) {
            Ok(()) => None,
            Err(e) if e.all_written => {
                env.notice(&format!(
                    "Written whole, then: {}. Expected: the ROM reboots and the drive disappears",
                    e.message
                ));
                Some(e.message)
            }
            Err(e) => {
                return Err(in_bootloader(
                    Message::error(format!(
                        "{name}: writing the UF2 file failed before its last byte ({})",
                        e.message
                    ))
                    .detail("the flash may hold a PARTIAL image; the ROM bootloader cannot be damaged")
                    .help("if the drive is still there, run again with --uf2-dir; otherwise hold BOOT while plugging the board in"),
                ));
            }
        };
        come_back(p, env, &name, &new_id, usb.as_deref(), None).map_err(|f| match late {
            Some(m) => Failure {
                kind: f.kind,
                nothing: f.nothing,
                // The come-back's own text, details and help stay; this
                // run's line goes with its details and its help after them.
                message: Box::new((*f.message)
                    .detail(format!(
                        "the UF2 file was written whole and the drive then disappeared ({m}), which is normal"
                    ))
                    .help("if the drive is mounted again the ROM is waiting: run again with --uf2-dir")),
            },
            None => f,
        })
    })();
    env.hold_interrupts(false);
    r
}

/// The plan as text (`--dry-run`).
pub(crate) fn describe(p: &FlashPlan) -> String {
    let t = &p.target;
    let mut s = String::new();
    let mut line = |l: String| {
        s.push_str(&l);
        s.push('\n');
    };
    line(format!("flash plan for {}:", p.name()));
    line(format!("  method        {} ({})", p.method.name(), p.why));
    line(format!(
        "  image         {} (build hash {:#018x}); flash pages from the ELF, the same pages as its UF2 file",
        t.elf.display(),
        t.build_hash
    ));
    let locks: Vec<String> = flow::identity_claims(p)
        .iter()
        .map(|c| match c {
            kiseki_link::owner::Claim::UsbId(i) => format!("`{i}`"),
            c => format!("{c:?}"),
        })
        .collect();
    line(format!(
        "  lock          {} for the whole run (refused while a daemon or another session owns it)",
        if locks.is_empty() {
            "the serial device".to_string()
        } else {
            format!("device id {}", locks.join(" and "))
        }
    ));
    let id = p
        .new_id
        .clone()
        .unwrap_or_else(|| "<the id it answered with before>".into());
    if let Some(dir) = &p.request.uf2_dir {
        line(format!(
            "  find          the boot drive mounted at {} (INFO_UF2.TXT must name {}); its USB port from the mount, else UNVERIFIED (identity not checked: --uf2-dir with --yes, or a terminal question)",
            dir.display(),
            crate::usb::RP2040_BOARD_ID
        ));
        line("  write         kiseki.uf2 to the drive, synced; the ROM writes and reboots (no read-back)".into());
    } else {
        match (&p.request.usb_path, &p.finding) {
            (Some(u), _) => line(format!(
                "  find          the RP2040 boot device ({}:{}) on USB {u} (named: which board it is is checked only after the write)",
                ROM_USB_ID.0, ROM_USB_ID.1
            )),
            (None, crate::Finding::ById { id, previous }) => line(format!(
                "  find          Kiseki USB device `{id}` in /dev/serial/by-id{}",
                previous
                    .as_ref()
                    .map(|p| format!(", else under its previous id `{p}`"))
                    .unwrap_or_default()
            )),
            (None, crate::Finding::Port(port)) => {
                line(format!("  find          the Kiseki device on {port}"));
            }
            // Never planned for the RP2040 ROM.
            (
                None,
                crate::Finding::Can { .. }
                | crate::Finding::KatapultUuid { .. }
                | crate::Finding::ProbeOnly { .. },
            ) => {}
        }
        if p.request.usb_path.is_none() {
            line(crate::firmware_change_line(&p.request));
            line("  check         Identify; on a matching schema (reads only): motors' enable and stream state".into());
            line(
                "                moving: refused; driver enabled: refused unless --force-release"
                    .into(),
            );
            line("                another schema: state unknown, confirmed like any unknown state (the bootloader request is frozen across schemas)".into());
            line(
                "                the board's USB port path (sysfs) must be known, else refused"
                    .into(),
            );
            line("  enter         kiseki/bootloader/enter (RomUsb)".into());
            line(format!(
                "  match         exactly one RP2040 boot device ({}:{}) on the SAME USB port path within {} s; others are ignored, several refused",
                ROM_USB_ID.0,
                ROM_USB_ID.1,
                p.timeouts.bootloader.as_secs()
            ));
        }
        line("  access        the boot device's usbfs node must be writable (udev rule: docs/user/examples/60-kiseki-rp2040.rules), else refused with the rule".into());
        line("  write         PICOBOOT: exclusive access, EXIT_XIP; per sector of the image: FLASH_ERASE (4 KiB), WRITE (256-byte pages)".into());
        line("                flash past the image's last sector is not touched".into());
        line("  verify        READ of every page, compared with the image; then REBOOT".into());
    }
    line(format!(
        "  come back     the device answers under id `{id}` within {} s on the same USB path, Identify, build hash {:#018x}",
        p.timeouts.come_back.as_secs(),
        t.build_hash
    ));
    line("  interrupt     Ctrl-C/SIGTERM/SIGHUP stop between sectors; the board is left in its ROM bootloader (flash again with --usb-path)".into());
    line("  nothing is touched by --dry-run".into());
    s
}
