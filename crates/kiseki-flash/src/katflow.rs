// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `katapult` method over USB serial (flash slice 2): after the common
//! checks of `flow.rs`, ask the running image to enter its bootloader (the
//! frozen request on any schema, K-924; the 1200-baud touch for an image
//! too old to know it, and for a board that does not answer Identify at
//! all, other firmware such as Klipper, K-929), wait for Katapult's USB
//! device on the USB port path the board was on, CONNECT and check what it
//! reports against the board file, write every block, EOF, read every block
//! back and compare, COMPLETE, then the come-back check of slice 1.

use crate::env::{EnterError, Env};
use crate::flow::{Pre, come_back};
use crate::katapult::assumed::Assumption;
use crate::katapult::client::{Client, KError, Port, Stage, transfer_verified};
use crate::katapult::proto::ConnectInfo;
use crate::{ExitKind, Failure, FlashPlan};
use kiseki_term::Message;
use std::path::{Path, PathBuf};

pub(crate) fn in_bootloader(m: impl Into<Message>) -> Failure {
    Failure {
        kind: ExitKind::InBootloader,
        message: Box::new(m.into()),
        nothing: None,
    }
}

/// The image as Katapult writes it, checked before anything is touched.
/// `elf`: the image file's bytes, read once by [`crate::flash`].
pub(crate) fn load_image(p: &FlashPlan, elf: &[u8]) -> Result<Vec<u8>, Failure> {
    let t = &p.target;
    let img = crate::image::flat_binary(elf, t.app_start, t.flash_end).map_err(|e| {
        Failure::refused(format!(
            "{}: {e}\nthe writable window ends at {:#010x}",
            t.elf.display(),
            t.flash_end
        ))
    })?;
    Ok(img)
}

/// The largest block this client handles: REQUEST_BLOCK's reply carries
/// the command echo and the address before the block, and a frame holds at
/// most 30 words, so 28 words (SEND_BLOCK's frame, address and block, would
/// allow 29; the reply is the tighter bound).
pub const MAX_BLOCK: u32 = 112;

/// Whether Katapult's MCU string names the board file's chip family: the
/// chip name up to its family and line (`STM32G0B1RE` -> `stm32g0b1`),
/// lower case, must occur in the string with everything but letters and
/// digits removed. A board chip that is one die with others
/// ([`SAME_DIE`]) also accepts a Katapult built for those.
pub fn mcu_matches(chip: &str, reported: &str) -> bool {
    let want: String = chip
        .to_ascii_lowercase()
        .chars()
        .take(crate::katapult::assumed::MCU_FAMILY_CHARS)
        .collect();
    let got: String = reported
        .to_ascii_lowercase()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    if want.is_empty() {
        return false;
    }
    let also = same_die(chip);
    got.contains(&want) || also.iter().any(|o| got.contains(o))
}

/// Board chip (the start of its family and line, lower case) -> the
/// Katapult MCU strings of the same die (or the part it clones) it also
/// accepts.
///
/// STM32H750: the H742/H743/H753 die (RM0433 Rev 9 covers all four).
/// Katapult offers its 128 KiB application offset only for H7 parts other
/// than the H750 (docs/katapult-interface.md), and the Sovol Zero's stock
/// layout uses that offset, so its Katapult was most likely built as an
/// H743 or H753 (user decision 2026-12-08: accept those; hardware test
/// 323 records the string). Unrelated chips (H723, G0B1, ...) stay refused.
///
/// GD32F425 (Sovol SV06 ACE main board): Katapult has no GigaDevice target;
/// the board runs a Katapult built for the STM32F407 it clones. Its flash,
/// read through the debug probe (2026-12-17), holds the MCU string
/// `stm32f407xx` (docs/katapult-interface.md "UART").
const SAME_DIE: &[(&str, &[&str])] = &[
    ("stm32h750", &["stm32h743", "stm32h753"]),
    ("gd32f425", &["stm32f407"]),
];

/// The Katapult MCU strings `chip` accepts besides its own ([`SAME_DIE`]).
pub(crate) fn same_die(chip: &str) -> &'static [&'static str] {
    let c = chip.to_ascii_lowercase();
    SAME_DIE
        .iter()
        .find(|(board, _)| c.starts_with(board))
        .map_or(&[][..], |(_, others)| *others)
}

/// What a CONNECT reply must say for this target; `Err` names the mismatch.
pub fn check_connect(p: &FlashPlan, info: &ConnectInfo) -> Result<(), String> {
    let t = &p.target;
    if info.app_start != t.app_start && p.request.backup.is_some() {
        return Err(format!(
            "Katapult's application starts at {:#010x}, the board file's bootloader offset gives {:#010x}: \
             check `bootloader \"katapult\" offset=` in the board file (a backup reads from Katapult's application start)",
            info.app_start, t.app_start
        ));
    }
    if info.app_start != t.app_start {
        return Err(format!(
            "Katapult's application starts at {:#010x}, the image is linked for {:#010x} \
             (board file / bootloader option offset): build the image for the offset this Katapult was built with",
            info.app_start, t.app_start
        ));
    }
    if info.block_size == 0 || !info.block_size.is_multiple_of(4) || info.block_size > MAX_BLOCK {
        return Err(format!(
            "Katapult reports a block size of {} bytes; this client handles multiples of 4 up to {MAX_BLOCK}",
            info.block_size
        ));
    }
    if !mcu_matches(&t.chip, &info.mcu) {
        return Err(format!(
            "Katapult reports MCU `{}`, the board file says {}: another board on this port?",
            info.mcu, t.chip
        ));
    }
    Ok(())
}

/// Whether the image, sent in blocks of the size CONNECT reported, stays
/// below `end`: the last block is padded to a whole block, so a block size
/// that does not divide the application area can address past the flash
/// end even when the image itself fits (delta review finding 1). `Err`
/// names the overrun.
pub fn check_extent(
    app_start: u32,
    block_size: u32,
    img_len: usize,
    end: u32,
) -> Result<(), String> {
    let bs = u64::from(block_size.max(1));
    let total = (img_len as u64).div_ceil(bs).max(1);
    let last_end = u64::from(app_start) + total * bs;
    if last_end > u64::from(end) {
        return Err(format!(
            "with Katapult's block size of {block_size} bytes the last block would end at {last_end:#010x}, \
             past the end of the flash Katapult may write ({end:#010x})"
        ));
    }
    Ok(())
}

/// What is checked of a board that did not answer Identify before it is
/// sent the 1200-baud touch (K-929).
const UNCHECKED_TOUCHED: &str =
    "only Katapult's chip family and application start are checked, after the touch and CONNECT";

/// The refusal of [`confirm_reset`] when something must be confirmed and
/// there is no terminal to ask (a pre-check's too, [`check_reasons`]).
fn unconfirmable(env: &dyn Env, name: &str, reasons: &[String]) -> Result<(), Failure> {
    if !reasons.is_empty() && !env.interactive() {
        return Err(Failure::refused(
            Message::error(format!("{name}: not confirmed and no terminal to ask"))
                .help("run it on a terminal, or with --accept-unknown-state")
                .list("To confirm", reasons.to_vec()),
        ));
    }
    Ok(())
}

/// A pre-check's end: [`unconfirmable`], and on a terminal what the run
/// itself will ask about.
pub(crate) fn check_reasons(
    env: &mut dyn Env,
    name: &str,
    reasons: &[String],
) -> Result<(), Failure> {
    unconfirmable(env, name, reasons)?;
    for c in reasons {
        env.notice(c);
    }
    Ok(())
}

/// The confirmation before the reset (slice 1's rule): the lines above it
/// say what is about to happen, the question is `Continue?`.
pub(crate) fn confirm_reset(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    reasons: &[String],
) -> Result<(), Failure> {
    crate::flow::stop_if_interrupted(env, name)?;
    unconfirmable(env, name, reasons)?;
    if !reasons.is_empty() {
        env.gap();
        for c in reasons {
            env.notice(c);
        }
        if !crate::confirm::go_ahead(env) {
            return Err(Failure::refused("not confirmed"));
        }
    } else if env.interactive()
        && !p.request.yes
        && !p.request.restore.as_ref().is_some_and(|s| s.confirmed)
    {
        env.gap();
        if !crate::confirm::go_ahead(env) {
            return Err(Failure::refused("not confirmed"));
        }
    }
    Ok(())
}

/// The method's part after the common checks: the board runs Kiseki on
/// `pre.path`.
pub(crate) fn run(
    p: &FlashPlan,
    env: &mut dyn Env,
    pre: Pre,
    img: &[u8],
) -> Result<String, Failure> {
    let Pre {
        name,
        path,
        usb_before,
        answered_id,
        answered,
        new_id,
        known,
        confirm: reasons,
        schema_ok,
        no_identify,
        check,
        ..
    } = pre;
    let Some(path) = path else {
        return Err(Failure::refused(
            Message::error(format!(
                "{name} was not found on its link: Katapult is reached through the running image"
            ))
            .help("a board already waiting in Katapult is named with --port <its node>"),
        ));
    };
    let shown = path.display().to_string();
    let (usb_id, serial) = usb_before
        .as_deref()
        .and_then(|u| {
            env.usb_ttys()
                .into_iter()
                .find(|t| t.node == path && t.usb_path == u)
                .map(|t| (Some(t.usb_id), t.serial))
        })
        .unwrap_or_default();
    // The bootloader is matched to this board by the USB port path only.
    let Some(usb) = usb_before else {
        return Err(Failure::refused(
            Message::error(format!(
                "{name} on {shown}: no USB port path in sysfs, so the bootloader could not be matched to this board"
            ))
            .help("a board already waiting in Katapult is named with --port <its node>"),
        ));
    };
    // K-929: a board that did not answer Identify has its identity
    // unchecked: the shared rule (confirm.rs, user decision 2026-12-02),
    // --port being the naming flag; a board found by its Kiseki id is
    // named by --port too to go ahead without a question.
    let identity = if no_identify {
        env.notice(&format!(
            "Which board is on {shown} is not checked: {UNCHECKED_TOUCHED}"
        ));
        Some(crate::confirm::decide(
            env,
            p.request.yes,
            p.request.port.is_some(),
            &format!("--port {shown}"),
            &name,
            UNCHECKED_TOUCHED,
        )?)
    } else {
        None
    };
    // A restore: the board is the record's, as far as it shows before the
    // reset.
    crate::restore::check_before(
        p,
        match &known {
            crate::flow::Known::State(st) => st.uid_hash,
            crate::flow::Known::Unknown(_) => None,
        },
        usb_id.as_deref(),
        serial.as_deref(),
    )?;
    if check {
        check_reasons(env, &name, &reasons)?;
    } else {
        // Before the notice that says the reset is about to happen (K-776).
        crate::flow::stop_if_interrupted(env, &name)?;
    }
    // Decision 9: a board that does not answer Kiseki's Identify is asked
    // Klipper's identify (nothing else) before the touch; a Klipper board
    // must be one for this chip. One that does not answer as Klipper gets
    // the touch as before (K-929). The pre-check asks it too, so that a
    // run of every device refuses such a board before the first write.
    let klipper = if no_identify {
        crate::klipper::ask_identify(p, env, &name, &shown, 250_000, None)?
    } else {
        None
    };
    if check {
        if no_identify {
            // The backup's directory, as before the reset below.
            crate::backup::check_dir(p)?;
        }
        return Ok(crate::flow::prechecked(&name));
    }
    env.gap();
    if let Some(d) = &klipper {
        for l in crate::klipper::confirm_lines(p, &shown, d, "the 1200-baud touch", "") {
            env.notice(&l);
        }
        env.notice(&format!("It is reset {}", crate::backup::purpose(p, img)));
        crate::backup::before_reset(p, env)?;
    } else if no_identify {
        // K-929 (user decisions 2026-12-16): neither Kiseki nor Katapult
        // answers, so the touch is sent directly; the identity and the
        // state are confirmed below (one question).
        env.notice(&format!(
            "{shown} does not answer Identify and is not in Katapult: resetting it into Katapult by the 1200-baud touch {}",
            crate::backup::purpose(p, img)
        ));
        env.notice(
            "No other host (Klipper or another) may be using this board: the touch resets it under that host",
        );
        // It did not answer Klipper's identify, which a slow or busy
        // Klipper board can miss: the touch may still reach Klipper.
        env.notice(&crate::klipper::rom_loader_note(p, ""));
        crate::backup::before_reset(p, env)?;
    } else {
        env.notice(&format!(
            "Resetting into Katapult {}",
            crate::backup::purpose(p, img)
        ));
    }
    let origin = crate::backup::Origin {
        ran: match &answered {
            _ if klipper.is_some() => crate::backup::Ran::Klipper {
                evidence: format!("{shown} answers Klipper's identify: app Klipper"),
                version: klipper.as_ref().and_then(|d| d.version.clone()),
                mcu: klipper.as_ref().and_then(|d| d.mcu.clone()),
            },
            Some(i) if !no_identify => crate::backup::Ran::Kiseki {
                device_id: i.device_id.to_string(),
                build_hash: i.build_hash,
                image_id: i.image_id,
            },
            _ => crate::backup::Ran::Other {
                evidence: format!("{shown} does not answer Kiseki's Identify"),
            },
        },
        link: crate::backup::LinkRec::Usb {
            usb_path: Some(usb.clone()),
            usb_id,
            serial,
            katapult_serial: None,
        },
        uid_hash: match &known {
            crate::flow::Known::State(st) => st.uid_hash,
            crate::flow::Known::Unknown(_) => None,
        },
    };
    if identity == Some(crate::confirm::Unchecked::Ask) && reasons.is_empty() {
        // --accept-unknown-state --yes without --port: the identity is
        // still asked (confirm_reset asks nothing after --yes).
        crate::flow::stop_if_interrupted(env, &name)?;
        env.gap();
        if !crate::confirm::go_ahead(env) {
            return Err(Failure::refused("not confirmed"));
        }
    } else {
        // Asks once on a terminal unless --yes, and always with reasons.
        confirm_reset(p, env, &name, &reasons)?;
    }

    env.hold_interrupts(true);
    let r = (|| {
        // Enter the bootloader: the frozen request on any schema (K-924);
        // an image too old to know it (or one whose port cannot be opened
        // for it, on another schema) gets the 1200-baud touch, and so does
        // a board that does not answer Identify (K-929).
        let touch = if no_identify {
            true
        } else {
            match env.open(&shown) {
                Ok(mut s) => match s.enter_bootloader() {
                    Ok(
                        kiseki_proto::BootloaderKind::Katapult
                        | kiseki_proto::BootloaderKind::Simulated,
                    ) => {
                        env.gap();
                        env.line("Entering Katapult");
                        false
                    }
                    Ok(k) => {
                        return Err(Failure::refused_written(
                        Message::error(format!(
                            "{name} runs an image built for bootloader {k:?}, not Katapult: it would not reset into Katapult"
                        ))
                        .help("flash it by the method its image was built for"),
                    ));
                    }
                    Err(e @ EnterError::Refused(_)) => {
                        return Err(Failure::refused_written(format!(
                            "{name} refused to enter its bootloader ({e})"
                        )));
                    }
                    Err(EnterError::NotUnderstood(e)) => {
                        env.gap();
                        env.notice(&format!(
                        "The image does not know the bootloader request ({e}): entering Katapult by the 1200-baud touch"
                    ));
                        true
                    }
                    Err(EnterError::NoReply(e)) => {
                        // The board resets right after its reply, so the reply
                        // can be lost; whether it reset is what the wait for
                        // Katapult on its USB path shows.
                        env.gap();
                        env.notice(&format!(
                            "No reply to the bootloader request ({e}); it may be resetting"
                        ));
                        false
                    }
                },
                Err(e) if schema_ok => {
                    return Err(Failure::refused(format!("{name}: {e}")));
                }
                Err(e) => {
                    env.gap();
                    env.notice(&format!(
                    "{shown} cannot be opened for the bootloader request ({e}): entering Katapult by the 1200-baud touch"
                ));
                    true
                }
            }
        };
        if touch {
            let doubt = env.touch_1200(&shown).map_err(|e| {
                if crate::flow::held_by_another(&e) {
                    crate::flow::port_held(&name, &e)
                } else {
                    Failure::refused(format!("{name}: the 1200-baud touch failed ({e})"))
                }
            })?;
            if let Some(e) = doubt {
                // The board resets on DTR falling, so that request can
                // fail as the device leaves the bus (ksk-pkgs): whether it
                // reset is what the wait for Katapult on its USB path shows.
                env.notice(&format!(
                    "The 1200-baud touch ended with an error ({e}); it may be resetting"
                ));
            }
        }
        let node = wait_for_katapult(p, env, &name, &usb, no_identify, klipper.is_some())?;
        let port = crate::env::retry_open(
            env,
            |env| node_on(env, &node, Some(&usb)),
            |env| env.open_katapult(&node),
        )
        .map_err(|e| {
            in_bootloader(
                Message::error(format!(
                    "{name} is in Katapult on {} but cannot be opened ({e})",
                    node.display()
                ))
                .detail("its old image is intact; it waits in Katapult (power-cycling starts the old image)")
                .detail(recover(&node))
                .help("`Permission denied`: check the udev rule and the `dialout` group (docs/user/05-flashing.md); \
                       `busy`: another program (ModemManager) holds the port"),
            )
        })?;
        let origin = with_katapult_serial(env, &origin, &node);
        write(p, env, &name, port, img, &node, &usb, &origin)?;
        if p.request.no_image() {
            return come_back_backup(p, env, &name, Some(&usb), &origin);
        }
        come_back(p, env, &name, &new_id, Some(&usb), answered_id.as_deref())
    })();
    env.hold_interrupts(false);
    r
}

/// A board already in Katapult, on the node the user named.
pub(crate) fn already_in(
    p: &FlashPlan,
    env: &mut dyn Env,
    port: &str,
    img: &[u8],
) -> Result<String, Failure> {
    let name = p.name();
    let new_id = match p.new_id.clone() {
        Some(i) => i,
        None if p.request.no_image() => String::new(),
        None => {
            return Err(Failure::refused(format!(
                "{name}: {port} is a Katapult bootloader and the image has no device id: nothing could be checked after the flash"
            )));
        }
    };
    let node = PathBuf::from(port);
    let usb = env.usb_path(&node);
    env.heading(&name, port);
    env.notice(&format!(
        "Found bare Katapult bootloader{}",
        usb.as_deref()
            .map(|u| format!(" on USB {u}"))
            .unwrap_or_default()
    ));
    if p.target.chip_suffix && !p.request.no_image() {
        env.notice(&format!(
            "Chip suffix not checked: whether it gives `{new_id}` is seen only when it comes back"
        ));
    }
    env.gap();
    env.notice(&crate::backup::directly(p));
    crate::backup::before_reset(p, env)?;
    // The identity is not checked: the shared rule (confirm.rs), --port
    // being the naming flag.
    crate::confirm::ask(
        env,
        p.request.yes,
        true,
        &format!("--port {port}"),
        &name,
        "only the chip family and the application start are checked, after CONNECT",
    )?;
    env.hold_interrupts(true);
    let r = (|| {
        let kp = crate::env::retry_open(
            env,
            |env| node_on(env, &node, usb.as_deref()),
            |env| env.open_katapult(&node),
        )
        .map_err(|e| {
            Failure::refused(
                Message::error(format!("{port}: {e}"))
                    .detail("the board is still in Katapult")
                    .help("`Permission denied`: check the udev rule and the `dialout` group (docs/user/05-flashing.md); \
                           `busy`: another program (ModemManager) holds the port"),
            )
        })?;
        let usb_shown = usb.clone().unwrap_or_else(|| "?".into());
        let origin = crate::backup::Origin {
            ran: crate::backup::Ran::Unknown {
                evidence: "already waiting in Katapult".into(),
            },
            link: crate::backup::LinkRec::Usb {
                usb_path: usb.clone(),
                usb_id: None,
                serial: None,
                katapult_serial: None,
            },
            uid_hash: None,
        };
        let origin = with_katapult_serial(env, &origin, &node);
        write(p, env, &name, kp, img, &node, &usb_shown, &origin)?;
        if p.request.no_image() {
            return come_back_backup(p, env, &name, usb.as_deref(), &origin);
        }
        come_back(p, env, &name, &new_id, usb.as_deref(), None)
    })();
    env.hold_interrupts(false);
    r
}

/// `origin` with the USB serial number of the Katapult device on `node`
/// (sysfs), for the backup record.
fn with_katapult_serial(
    env: &dyn Env,
    origin: &crate::backup::Origin,
    node: &Path,
) -> crate::backup::Origin {
    let mut o = origin.clone();
    if let crate::backup::LinkRec::Usb {
        katapult_serial, ..
    } = &mut o.link
    {
        *katapult_serial = env
            .usb_ttys()
            .into_iter()
            .find(|t| t.node == node)
            .and_then(|t| t.serial);
    }
    o
}

/// Whether `node` is still a serial node of the USB device on `usb`
/// (unknown `usb`: no).
fn node_on(env: &dyn Env, node: &Path, usb: Option<&str>) -> bool {
    usb.is_some_and(|u| {
        env.usb_ttys()
            .iter()
            .any(|t| t.node == node && t.usb_path == u)
    })
}

/// Poll for exactly one Katapult USB device on `usb`. `other`: the board
/// did not answer as Kiseki and was sent the 1200-baud touch (K-929).
fn wait_for_katapult(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    usb: &str,
    other: bool,
    klipper: bool,
) -> Result<PathBuf, Failure> {
    let clock = env.clock();
    let end = clock.now() + p.timeouts.bootloader;
    let mut roms: Vec<String> = Vec::new();
    let other_help = || {
        format!(
            "install Katapult (docs/user/05-flashing.md \"Installing Katapult\"), its application starting at {:#010x}, \
             or enter it by hand (double reset, button) and name it with --port",
            p.target.app_start
        )
    };
    loop {
        crate::klipper::note_rom_loaders(env, &mut roms);
        // A ROM loader on the board's own USB path: it is not in Katapult
        // and will not be, so the message comes at once rather than after
        // the wait.
        let on_path = format!(" on {usb}");
        if let Some(rom) = roms.iter().find(|r| r.ends_with(&on_path)) {
            let m = Message::error(format!(
                "{name} entered its ROM loader on USB {usb} ({rom}), not Katapult: nothing was written"
            ));
            return Err(Failure::failed(
                crate::klipper::not_in_katapult(m, &roms, klipper).help(other_help()),
            ));
        }
        let ttys = env.usb_ttys();
        let kats: Vec<_> = ttys
            .iter()
            .filter(|t| t.usb_path == usb && t.is_katapult())
            .collect();
        match kats.as_slice() {
            [k] => {
                env.line(&format!("Katapult on {}", k.node.display()));
                return Ok(k.node.clone());
            }
            [] => {}
            many => {
                return Err(in_bootloader(
                    Message::error(format!(
                        "{} Katapult devices on USB {usb}, where {name} was: written to none of them",
                        many.len()
                    ))
                    .help("name the right one with --port")
                    .list(
                        "Katapult devices",
                        many.iter()
                            .map(|t| t.node.display().to_string())
                            .collect(),
                    ),
                ));
            }
        }
        // Decision 9: after the touch of a board that did not answer as
        // Kiseki, Katapult not found (interrupted or the wait over) means
        // it may be in its ROM loader.
        if env.interrupted() {
            let m = Message::error(format!(
                "interrupted while waiting for {name}'s bootloader: nothing was written"
            ));
            return Err(Failure::failed(if other {
                crate::klipper::not_in_katapult(m, &roms, klipper)
                    .detail(format!(
                        "or it waits in Katapult on USB {usb} (run this again), or its firmware did not reset and runs it still"
                    ))
                    .help(other_help())
            } else {
                m.detail("its old image is intact; it waits in Katapult (power-cycle to start the old image) or runs the old image")
            }));
        }
        if clock.now() >= end {
            let seen: Vec<String> = ttys
                .iter()
                .map(|t| format!("{} (USB {}, {})", t.node.display(), t.usb_path, t.usb_id))
                .collect();
            let m = Message::error(format!(
                "no Katapult device appeared on USB {usb}, where {name} was, within {} s: nothing was written",
                p.timeouts.bootloader.as_secs()
            ));
            let m = if other {
                let m = crate::klipper::not_in_katapult(m, &roms, klipper);
                let m = if klipper {
                    m
                } else {
                    m.detail(format!(
                        "or {name}'s firmware does not reset on the 1200-baud touch and runs it still"
                    ))
                };
                m.help(other_help())
            } else {
                m.detail(format!(
                    "{name} is probably running its old image (the reset did not reach Katapult)"
                ))
                .help("check `ks-device devices`, or name a waiting Katapult with --port")
            };
            return Err(Failure::failed(m.list("USB serial devices", seen)));
        }
        clock.sleep(p.timeouts.poll);
    }
}

/// Both recoveries for a board left in Katapult: the same run again on the
/// waiting node, and the debug probe, which does not depend on any
/// assumption about Katapult's replies. A line of its own at the end of a
/// failure.
fn recover(node: &Path) -> String {
    format!(
        "recover: run again with --port {} --yes while it waits, or flash through the debug probe \
         (--flash-method probe-rs --dead-board, which does not depend on Katapult's replies)",
        node.display()
    )
}

/// The note added when a reply contradicted an assumed layout: a line of
/// its own in the failure.
pub(crate) fn layout_note(a: Option<Assumption>) -> Option<String> {
    a.map(|a| {
        format!("the reply contradicts {a}: report this message (docs/katapult-interface.md)")
    })
}

/// What the block at the application start holds before the write, as a
/// diagnostic for open question 4 (does REQUEST_BLOCK read the flash): an
/// image's vector table (stack pointer in RAM, reset vector in the
/// application area, odd for Thumb) shows the flash's current contents.
pub fn describe_first_block(b: &[u8], app_start: u32, flash_end: u32) -> String {
    let w = |i: usize| crate::katapult::proto::word(b, i).unwrap_or(0);
    let (sp, reset) = (w(0), w(1));
    if b.iter().all(|&x| x == 0xFF) {
        "erased (no application)".into()
    } else if (0x2000_0000..0x4000_0000).contains(&sp)
        && reset & 1 == 1
        && (app_start..flash_end).contains(&(reset & !1))
    {
        "application firmware".into()
    } else {
        format!("neither erased nor a vector table (first words {sp:#010x} {reset:#010x})")
    }
}

/// CONNECT, check, the non-destructive read-back check, write, verify,
/// COMPLETE.
///
/// Every unconfirmed reply layout is first exercised by a command that
/// changes nothing (CONNECT, then REQUEST_BLOCK of the first and the last
/// block the image will occupy); if one is not as assumed, COMPLETE is sent
/// and nothing is written. SEND_BLOCK's reply can only be seen by sending
/// one: its layout is checked on the first block (which may already have
/// erased the first page). A wrong assumption after the write never ends
/// in COMPLETE. The read-back after the write is an early diagnostic; what
/// proves the write is the come-back check (the new image boots and
/// reports the build hash just built).
#[allow(clippy::too_many_arguments)]
fn write(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    port: Box<dyn Port>,
    img: &[u8],
    node: &Path,
    usb: &str,
    origin: &crate::backup::Origin,
) -> Result<(), Failure> {
    let at = format!("{} (USB {usb})", node.display());
    let c = Client::new(port, env.clock());
    write_session(p, env, name, c, img, &at, &recover(node), origin)
}

/// The come-back check after a backup over USB: a board that ran Kiseki
/// comes back as it ran (its id, build hash and image id), any other a
/// USB device other than Katapult on its USB port path.
fn come_back_backup(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    usb: Option<&str>,
    origin: &crate::backup::Origin,
) -> Result<String, Failure> {
    // A restore: what the record says ran.
    let origin = &crate::restore::expected(p, origin);
    let r = match &origin.ran {
        crate::backup::Ran::Kiseki {
            device_id,
            build_hash,
            image_id,
        } => {
            let q = crate::backup::as_it_ran(p, device_id, *build_hash, *image_id);
            come_back(&q, env, name, device_id, usb, Some(device_id))
        }
        _ => crate::backup::come_back_usb_other(p, env, name, usb, origin),
    };
    crate::backup::finish(p, name, r)
}

/// [`write`] on a session already open: `at` names where the bootloader
/// is (for messages), `again` is the recovery text, `origin` what the
/// entry path knew of the board (a backup's record). A backup
/// ([`crate::Request::backup`]) reads instead of writing, after the same
/// CONNECT checks ([`crate::backup::session`]).
#[allow(clippy::too_many_arguments)]
pub(crate) fn write_session(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    mut c: Client<Box<dyn Port>>,
    img: &[u8],
    at: &str,
    again: &str,
    origin: &crate::backup::Origin,
) -> Result<(), Failure> {
    let info = c.connect().map_err(|e| {
        let note = layout_note(match &e {
            KError::Layout { assumption, .. } => Some(*assumption),
            _ => None,
        });
        in_bootloader(
            Message::error(format!(
                "Katapult on {at} does not answer CONNECT as expected ({e})"
            ))
            .detail(format!(
                "nothing was written, {name}'s old image is intact (power-cycle to start it)"
            ))
            .detail_opt(note)
            .detail(again),
        )
    })?;
    env.gap();
    env.line(&format!(
        "Katapult reports: MCU `{}`, application at {:#010x}, block {} bytes, version `{}`",
        info.mcu, info.app_start, info.block_size, info.version
    ));
    // Assumed (not confirmed): Katapult accepts COMPLETE in a session with
    // nothing written and starts the application.
    let abort = |c: &mut Client<Box<dyn Port>>| match c.complete() {
        Ok(()) if p.request.backup.is_some() => {
            "COMPLETE was sent: its firmware should start again".to_string()
        }
        Ok(()) => "COMPLETE was sent: the old image should start again".to_string(),
        Err(e) => format!("COMPLETE failed ({e}): it waits in Katapult"),
    };
    let end = p.target.flash_end;
    if let Err(why) = check_connect(p, &info)
        .and_then(|()| check_extent(info.app_start, info.block_size, img.len(), end))
    {
        let r = abort(&mut c);
        let (what, done) = if p.request.backup.is_some() {
            ("reading", "nothing was read or written")
        } else {
            ("writing", "nothing was written")
        };
        return Err(Failure::failed(
            Message::error(format!("refused before {what}: {why}")).detail(format!("{done}; {r}")),
        ));
    }
    if p.request.backup.is_some() {
        return crate::backup::session(p, env, name, &mut c, &info, at, again, origin);
    }
    // A restore: the Katapult the backup was read from, as far as it shows.
    match crate::restore::check_session(p, &info, origin) {
        Ok(None) => {}
        Ok(Some(why)) => {
            // Nothing of the identity could be compared: the board's own
            // question (or --yes --accept-unknown-state), asked here.
            let spec = p
                .request
                .restore
                .as_ref()
                .ok_or_else(|| Failure::failed("not a restore"))?;
            if let Err(f) = crate::restore::unchecked_identity(p, env, spec, &why, false) {
                let r = abort(&mut c);
                return Err(Failure::failed(
                    (*f.message)
                        .clone()
                        .detail(format!("nothing was written; {r}")),
                ));
            }
        }
        Err(why) => {
            let r = abort(&mut c);
            return Err(Failure::failed(
                Message::error(format!("refused before writing: {why}"))
                    .detail(format!("nothing was written; {r}")),
            ));
        }
    }
    // The automatic backup of a board that did not answer as Kiseki, before
    // anything is written (a failure has sent COMPLETE).
    crate::backup::auto_session(p, env, name, &mut c, &info, at, again, origin)?;
    let block = info.block_size as usize;
    let total = img.len().div_ceil(block);
    let last = info.app_start + ((total.max(1) - 1) * block) as u32;
    match c.preflight(info.app_start, last, block) {
        Ok((first, _)) => env.line(&format!(
            "Existing contents: {}",
            describe_first_block(&first, info.app_start, p.target.flash_end)
        )),
        Err(e) => {
            let note = layout_note(match &e {
                KError::Layout { assumption, .. } => Some(*assumption),
                _ => None,
            });
            let r = abort(&mut c);
            return Err(Failure::failed(
                Message::error(format!(
                    "the read-back check of the blocks at {:#010x} and {last:#010x} failed ({e})",
                    info.app_start
                ))
                .detail(format!("nothing was written; {r}"))
                .detail_opt(note)
                .detail(again),
            ));
        }
    }
    env.gap();
    let l = format!(
        "writing {} bytes ({total} blocks of {block}) to {}:",
        img.len(),
        kiseki_term::bold(format!("{:#010x}", info.app_start))
    );
    env.line(&l);
    // A restore: the read-back's sha256 must be the record's before
    // COMPLETE.
    let digest = p.request.restore.as_ref().map(|s| s.record.sha256.as_str());
    let r = {
        let env_ro: &dyn Env = env;
        transfer_verified(
            &mut c,
            info.app_start,
            block,
            img,
            digest,
            &mut || env_ro.interrupted(),
            &mut |ph, d, t| env_ro.progress(ph, d, t),
        )
    };
    let st = c.stats;
    match r {
        Ok(()) => {
            env.gap();
            env.line(&format!(
                "Done: verified {total} blocks ({} resends, {} NACKs){}",
                st.resends,
                st.nacks,
                if digest.is_some() {
                    "; the read-back's sha256 is the record's"
                } else {
                    ""
                }
            ));
            Ok(())
        }
        Err(e) => {
            let intr = e.why == "interrupted";
            let head = if intr {
                "flash interrupted"
            } else {
                "flash failed"
            };
            let note = layout_note(e.assumption());
            Err(match e.stage {
                Stage::BeforeWrite => {
                    let r = abort(&mut c);
                    Failure::failed(
                        Message::error(format!("{head} before the first block")).detail(format!(
                            "nothing was written, {name}'s old image is intact; {r}"
                        )),
                    )
                }
                Stage::Writing { done: 0, .. } if e.assumption().is_some() => {
                    in_bootloader(
                        Message::error(format!("{head} at the first block ({})", e.why))
                            .detail(format!(
                                "the first page at {:#010x} was erased: {name} has NO runnable application and waits in Katapult",
                                info.app_start
                            ))
                            .detail("the bootloader itself is intact; COMPLETE was not sent")
                            .detail_opt(note)
                            .detail(again)
                            .help("run the flash again once the cause is fixed (until then it fails the same way)"),
                    )
                }
                Stage::Writing { done, total } => in_bootloader(
                    Message::error(format!(
                        "{head} at block {} of {total}, address {:#010x} ({})",
                        done + 1,
                        info.app_start as usize + done * block,
                        e.why
                    ))
                    .detail(format!(
                        "{name} holds a PARTIAL image and waits in Katapult; the bootloader itself is intact"
                    ))
                    .detail_opt(note)
                    .detail(again),
                ),
                Stage::Verifying => in_bootloader(
                    Message::error(format!(
                        "{head} while reading the image back ({})",
                        e.why
                    ))
                    .detail(format!(
                        "every block was written, not every block was checked; {name} waits in Katapult, not started (COMPLETE was not sent)"
                    ))
                    .detail_opt(note)
                    .detail(again),
                ),
                Stage::Mismatch { .. } => in_bootloader(
                    Message::error(format!("VERIFY FAILED: {}", e.why))
                    .detail(format!(
                        "{name} holds a damaged image and waits in Katapult, not started"
                    ))
                    .detail(again),
                ),
                Stage::Completing => {
                    // The bootloader resets right after its reply, so the
                    // reply can be lost with the USB device; whether the
                    // new image started is what the come-back check sees.
                    env.gap();
                    env.line(&format!("Done: verified {total} blocks"));
                    env.notice(&format!(
                            "COMPLETE was not acknowledged ({}): checking whether the new image started",
                            e.why
                        ),
                    );
                    return Ok(());
                }
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::mcu_matches;

    #[test]
    fn mcu_family_match() {
        assert!(mcu_matches("STM32G0B1RE", "stm32g0b1xx"));
        assert!(mcu_matches("STM32G0B1RE", "STM32G0B1"));
        assert!(mcu_matches("STM32H723ZG", "stm32h723xx"));
        // Sovol Zero main board: an H750 Katapult, or one built as an H743
        // or H753 (the same die; user decision 2026-12-08) is accepted.
        assert!(mcu_matches("STM32H750VB", "stm32h750xx"));
        assert!(mcu_matches("STM32H750VB", "stm32h743xx"));
        assert!(mcu_matches("STM32H750VB", "STM32H753"));
        // The H743 takes its own string, not the H750's.
        assert!(mcu_matches("STM32H743VI", "stm32h743xx"));
        assert!(!mcu_matches("STM32H743VI", "stm32h750xx"));
        // Other chips stay refused for the H750 ...
        assert!(!mcu_matches("STM32H750VB", "stm32h723xx"));
        assert!(!mcu_matches("STM32H750VB", "stm32g0b1xx"));
        assert!(!mcu_matches("STM32H750VB", "stm32h742xx"));
        // ... and the H750's die list is not accepted the other way round.
        assert!(!mcu_matches("STM32H723ZG", "stm32h743xx"));
        assert!(!mcu_matches("STM32H723ZG", "stm32h750xx"));
        assert!(!mcu_matches("STM32G0B1RE", "stm32f446xx"));
        assert!(!mcu_matches("STM32G0B1RE", ""));
        assert!(mcu_matches("RP2040", "rp2040"));
        // Every F103 Katapult build is named stm32f103xe (USB or CAN).
        assert!(mcu_matches("STM32F103CB", "stm32f103xe"));
        // GD32F425 (SV06 ACE main board): a Katapult built for the STM32F407
        // it clones; no other F4.
        assert!(mcu_matches("GD32F425RE", "stm32f407xx"));
        assert!(mcu_matches("GD32F425VG", "STM32F407"));
        assert!(!mcu_matches("GD32F425RE", "stm32f446xx"));
        assert!(!mcu_matches("STM32F407VE", "gd32f425"));
    }
}
