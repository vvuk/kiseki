// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `katapult` method over USB serial (flash slice 2): after the common
//! checks of `flow.rs`, ask the running image to enter its bootloader (the
//! 1200-baud touch for an image on another schema), wait for Katapult's USB
//! device on the USB port path the board was on, CONNECT and check what it
//! reports against the board file, write every block, EOF, read every block
//! back and compare, COMPLETE, then the come-back check of slice 1.

use crate::env::Env;
use crate::flow::{Pre, come_back};
use crate::katapult::assumed::Assumption;
use crate::katapult::client::{Client, KError, Port, Stage, transfer};
use crate::katapult::proto::ConnectInfo;
use crate::{ExitKind, Failure, FlashPlan};
use std::path::{Path, PathBuf};

pub(crate) fn in_bootloader(m: impl Into<String>) -> Failure {
    Failure {
        kind: ExitKind::InBootloader,
        message: m.into(),
    }
}

/// The image as Katapult writes it, checked before anything is touched.
/// `elf`: the image file's bytes, read once by [`crate::flash`].
pub(crate) fn load_image(p: &FlashPlan, elf: &[u8]) -> Result<Vec<u8>, Failure> {
    let t = &p.target;
    let img = crate::image::flat_binary(elf, t.app_start, t.flash_end).map_err(|e| {
        Failure::refused(format!(
            "{}: {e} (the writable window ends at {:#010x}: kiseki_board::model::Mcu::window_end_kib). Nothing was touched",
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
    let also = SAME_DIE
        .iter()
        .find(|(board, _)| *board == want)
        .map_or(&[][..], |(_, others)| *others);
    got.contains(&want) || also.iter().any(|o| got.contains(o))
}

/// Board chip (family and line, lower case) -> the Katapult MCU strings of
/// the same die it also accepts.
///
/// STM32H750: the H742/H743/H753 die (RM0433 Rev 9 covers all four).
/// Katapult offers its 128 KiB application offset only for H7 parts other
/// than the H750 (docs/katapult-interface.md), and the Sovol Zero's stock
/// layout uses that offset, so its Katapult was most likely built as an
/// H743 or H753 (user decision 2026-12-08: accept those; hardware test
/// 323 records the string). Unrelated chips (H723, G0B1, ...) stay refused.
const SAME_DIE: &[(&str, &[&str])] = &[("stm32h750", &["stm32h743", "stm32h753"])];

/// What a CONNECT reply must say for this target; `Err` names the mismatch.
pub fn check_connect(p: &FlashPlan, info: &ConnectInfo) -> Result<(), String> {
    let t = &p.target;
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
            "Katapult reports MCU `{}`, the board file says {}: another board on this USB port?",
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

/// The confirmation before the reset (slice 1's rule).
fn confirm(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    what: &str,
    reasons: &[String],
) -> Result<(), Failure> {
    confirm_via(p, env, name, "Katapult", what, reasons)
}

/// The confirmation before the reset (slice 1's rule), through `via`.
pub(crate) fn confirm_via(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    via: &str,
    what: &str,
    reasons: &[String],
) -> Result<(), Failure> {
    let q = format!("Flash {name} through {via} ({what}) now (it resets)?");
    if !reasons.is_empty() {
        if !env.interactive() {
            return Err(Failure::refused(format!(
                "{name}: not confirmed and there is no terminal to ask:\n  {}\nRun it interactively, or (after supporting the axes) with --accept-unknown-state. Nothing was touched",
                reasons.join("\n  ")
            )));
        }
        for c in reasons {
            env.say(&format!("  - {c}"));
        }
        if !env.ask(&q) {
            return Err(Failure::refused("not confirmed; nothing was touched"));
        }
    } else if env.interactive() && !p.request.yes && !env.ask(&q) {
        return Err(Failure::refused("not confirmed; nothing was touched"));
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
        new_id,
        confirm: reasons,
        schema_ok,
        ..
    } = pre;
    let Some(path) = path else {
        return Err(Failure::refused(format!(
            "{name} was not found on its link: Katapult is reached through the running image. \
             If the board sits in Katapult already, name its serial node with --port. Nothing was touched"
        )));
    };
    let shown = path.display().to_string();
    // The bootloader is matched to this board by the USB port path only.
    let Some(usb) = usb_before else {
        return Err(Failure::refused(format!(
            "the USB port path of {name} on {shown} cannot be established (sysfs has no USB device for it): \
             the bootloader that appears after the reset could not be matched to this board. Nothing was touched. \
             If the board is already in Katapult, name its serial node with --port"
        )));
    };
    env.say(&format!(
        "about to reset {name} (`{}` on {shown}, USB {usb}) into Katapult and write {} bytes",
        answered_id.as_deref().unwrap_or("?"),
        img.len()
    ));
    confirm(p, env, &name, &format!("USB {usb}"), &reasons)?;

    env.hold_interrupts(true);
    let r = (|| {
        // Enter the bootloader.
        if schema_ok {
            let mut s = env
                .open(&shown)
                .map_err(|e| Failure::refused(format!("{name}: {e}. Nothing was reset")))?;
            match s.enter_bootloader() {
                Ok(
                    kiseki_proto::BootloaderKind::Katapult
                    | kiseki_proto::BootloaderKind::Simulated,
                ) => {
                    env.say(&format!("{name}: entering Katapult"));
                }
                Ok(k) => {
                    return Err(Failure::refused(format!(
                        "{name} runs an image built for bootloader {k:?}, not Katapult: it would not reset into Katapult. \
                         Nothing was reset; flash it by the method its image was built for"
                    )));
                }
                Err(e) if e.starts_with("refused") => {
                    return Err(Failure::refused(format!(
                        "{name} refused to enter its bootloader ({e}). Nothing was reset"
                    )));
                }
                Err(e) => {
                    // The board resets right after its reply, so the reply
                    // can be lost; whether it reset is what the wait for
                    // Katapult on its USB path shows.
                    env.say(&format!(
                        "{name}: no reply to the bootloader request ({e}); it may be resetting: waiting for Katapult on USB {usb}"
                    ));
                }
            }
        } else {
            env.say(&format!(
                "{name}: its image is on another schema, so the bootloader request may not decode: using the 1200-baud touch on {shown}"
            ));
            let doubt = env.touch_1200(&shown).map_err(|e| {
                Failure::refused(format!(
                    "{name}: the 1200-baud touch could not be made ({e}). Nothing was reset"
                ))
            })?;
            if let Some(e) = doubt {
                // The board resets on DTR falling, so that request can
                // fail as the device leaves the bus (ksk-pkgs): whether it
                // reset is what the wait for Katapult on its USB path shows.
                env.say(&format!(
                    "{name}: the 1200-baud touch ended with an error ({e}); it may be resetting: waiting for Katapult on USB {usb}"
                ));
            }
        }
        let node = wait_for_katapult(p, env, &name, &usb)?;
        let port = crate::env::retry_open(
            env,
            |env| node_on(env, &node, Some(&usb)),
            |env| env.open_katapult(&node),
        )
        .map_err(|e| {
            in_bootloader(format!(
                "{name} is in Katapult on {} (USB {usb}) but it cannot be opened ({e}); its old image is intact. \
                 It waits in Katapult (power-cycling it starts the old image instead). If the error is `Permission denied`, check the \
                 udev rule and the `dialout` group (docs/user/05-flashing.md); if it is `busy`, another program (ModemManager, for example) holds the port. {}",
                node.display(),
                recover(&node)
            ))
        })?;
        write(p, env, &name, port, img, &node, &usb)?;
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
    let Some(new_id) = p.new_id.clone() else {
        return Err(Failure::refused(format!(
            "{name}: {port} is a Katapult bootloader and the image has no device id: nothing could be checked after the flash. Nothing was touched"
        )));
    };
    let node = PathBuf::from(port);
    let usb = env.usb_path(&node);
    env.say(&format!(
        "{name}: {port} is a Katapult bootloader{} (no Kiseki image is running: nothing to check or release). \
         It is written with {name}'s image because --port names it. IDENTITY NOT CHECKED: which board this is can NOT be \
         checked, only its chip family ({}) and application start, after CONNECT",
        usb.as_deref().map(|u| format!(" on USB {u}")).unwrap_or_default(),
        p.target.chip
    ));
    if p.target.chip_suffix {
        env.say(&format!(
            "CHIP SUFFIX NOT CHECKED: a board in Katapult shows no chip id over USB, so whether it gives `{new_id}` is checked only \
             when it comes back; if it is another board of this kind, the run then fails naming the board that was flashed"
        ));
    }
    // The identity is not checked: the shared rule (confirm.rs), --port
    // being the naming flag.
    crate::confirm::ask(
        env,
        p.request.yes,
        true,
        &format!("--port {port}"),
        &name,
        &format!("Write {name}'s image through the Katapult on {port} (identity not checked)?"),
    )?;
    env.hold_interrupts(true);
    let r = (|| {
        let kp = crate::env::retry_open(
            env,
            |env| node_on(env, &node, usb.as_deref()),
            |env| env.open_katapult(&node),
        )
        .map_err(|e| {
            Failure::refused(format!(
                "{port}: {e}. Nothing was sent; the board is still in Katapult. If it persists with `Permission denied`, check the udev rule and the `dialout` group (docs/user/05-flashing.md); with `busy`, another program (ModemManager, for example) holds the port"
            ))
        })?;
        let usb_shown = usb.clone().unwrap_or_else(|| "?".into());
        write(p, env, &name, kp, img, &node, &usb_shown)?;
        come_back(p, env, &name, &new_id, usb.as_deref(), None)
    })();
    env.hold_interrupts(false);
    r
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

/// Poll for exactly one Katapult USB device on `usb`.
fn wait_for_katapult(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    usb: &str,
) -> Result<PathBuf, Failure> {
    let clock = env.clock();
    let end = clock.now() + p.timeouts.bootloader;
    loop {
        let ttys = env.usb_ttys();
        let kats: Vec<_> = ttys
            .iter()
            .filter(|t| t.usb_path == usb && t.is_katapult())
            .collect();
        match kats.as_slice() {
            [k] => {
                env.say(&format!(
                    "Katapult appeared on USB {usb}: {}",
                    k.node.display()
                ));
                return Ok(k.node.clone());
            }
            [] => {}
            many => {
                return Err(in_bootloader(format!(
                    "{} Katapult devices on USB {usb}, where {name} was: {}. Not written to any of them. \
                     Name the right one with --port",
                    many.len(),
                    many.iter()
                        .map(|t| t.node.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
        }
        if env.interrupted() {
            return Err(Failure::failed(format!(
                "interrupted while waiting for {name}'s bootloader: it was asked to reset into Katapult and was NOT written. \
                 Its old image is intact; it is waiting in Katapult (power-cycle to start the old image) or running the old image"
            )));
        }
        if clock.now() >= end {
            let seen: Vec<String> = ttys
                .iter()
                .map(|t| format!("{} (USB {}, {})", t.node.display(), t.usb_path, t.usb_id))
                .collect();
            return Err(Failure::failed(format!(
                "no Katapult device (USB id {}:{}) appeared on USB {usb}, where {name} was, within {} s. Nothing was written. \
                 USB serial devices seen: {}. Katapult devices on other ports are never used. {name} is probably running its old \
                 image (the reset did not reach Katapult) or waits in a bootloader with other USB ids; check with `kiseki-device devices`, \
                 power-cycle to start the old image, or name a waiting Katapult with --port",
                crate::usb::KATAPULT_USB_ID.0,
                crate::usb::KATAPULT_USB_ID.1,
                p.timeouts.bootloader.as_secs(),
                if seen.is_empty() {
                    "none".into()
                } else {
                    seen.join(", ")
                }
            )));
        }
        clock.sleep(p.timeouts.poll);
    }
}

/// Both recoveries for a board left in Katapult: the same run again on the
/// waiting node, and the debug probe, which does not depend on any
/// assumption about Katapult's replies.
fn recover(node: &Path) -> String {
    format!(
        "Recover: run the same command again with --port {} --yes while it waits (after a reset or power cycle reach Katapult by its \
         double reset or button); if that fails the same way, flash with the debug probe: the same `cargo build-fw ... --flash` \
         command with `--flash-method probe-rs --dead-board` (hardware test 229), which does not depend on Katapult's replies",
        node.display()
    )
}

/// The note added when a reply contradicted an assumed layout.
pub(crate) fn layout_note(a: Option<Assumption>) -> String {
    a.map(|a| {
        format!(
            " The reply contradicts {a}: the interface description needs correcting (report this message); \
             until then this Katapult cannot be flashed by this tool"
        )
    })
    .unwrap_or_default()
}

/// What the block at the application start holds before the write, as a
/// diagnostic for open question 4 (does REQUEST_BLOCK read the flash): an
/// image's vector table (stack pointer in RAM, reset vector in the
/// application area, odd for Thumb) shows the flash's current contents.
pub fn describe_first_block(b: &[u8], app_start: u32, flash_end: u32) -> String {
    let w = |i: usize| crate::katapult::proto::word(b, i).unwrap_or(0);
    let (sp, reset) = (w(0), w(1));
    if b.iter().all(|&x| x == 0xFF) {
        "erased (no application): REQUEST_BLOCK reads erased flash or an erased buffer".into()
    } else if (0x2000_0000..0x4000_0000).contains(&sp)
        && reset & 1 == 1
        && (app_start..flash_end).contains(&(reset & !1))
    {
        format!(
            "a vector table (stack {sp:#010x}, reset {reset:#010x}): the current image, so REQUEST_BLOCK reads the flash"
        )
    } else {
        format!(
            "neither erased nor a vector table (first words {sp:#010x} {reset:#010x}): if the board held an image, \
             REQUEST_BLOCK may not read the flash (open question 4); the come-back check decides"
        )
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
fn write(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    port: Box<dyn Port>,
    img: &[u8],
    node: &Path,
    usb: &str,
) -> Result<(), Failure> {
    let at = format!("{} (USB {usb})", node.display());
    let c = Client::new(port, env.clock());
    write_session(p, env, name, c, img, &at, &recover(node))
}

/// [`write`] on a session already open: `at` names where the bootloader
/// is (for messages), `again` is the recovery text.
pub(crate) fn write_session(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    mut c: Client<Box<dyn Port>>,
    img: &[u8],
    at: &str,
    again: &str,
) -> Result<(), Failure> {
    let info = c.connect().map_err(|e| {
        let note = layout_note(match &e {
            KError::Layout { assumption, .. } => Some(*assumption),
            _ => None,
        });
        in_bootloader(format!(
            "Katapult on {at} does not answer CONNECT as expected ({e}); nothing was written, {name}'s old image is intact. \
             Power-cycle to start the old image.{note} {again}"
        ))
    })?;
    env.say(&format!(
        "Katapult on {at}: MCU `{}`, application at {:#010x}, block {} bytes, version `{}`",
        info.mcu, info.app_start, info.block_size, info.version
    ));
    // Assumed (not confirmed): Katapult accepts COMPLETE in a session with
    // nothing written and starts the application.
    let abort = |c: &mut Client<Box<dyn Port>>| match c.complete() {
        Ok(()) => {
            "COMPLETE was sent: the old image should start again (if it does not, power-cycle)"
                .to_string()
        }
        Err(e) => format!(
            "COMPLETE failed ({e}): it waits in Katapult; power-cycle to start the old image"
        ),
    };
    let end = p.target.flash_end;
    if let Err(why) = check_connect(p, &info)
        .and_then(|()| check_extent(info.app_start, info.block_size, img.len(), end))
    {
        let r = abort(&mut c);
        return Err(Failure::failed(format!(
            "refused before writing: {why}. Nothing was written; {r}"
        )));
    }
    let block = info.block_size as usize;
    let total = img.len().div_ceil(block);
    let last = info.app_start + ((total.max(1) - 1) * block) as u32;
    match c.preflight(info.app_start, last, block) {
        Ok((first, _)) => env.say(&format!(
            "read-back check before writing: blocks at {:#010x} and {last:#010x} read as assumed; the first holds {}",
            info.app_start,
            describe_first_block(&first, info.app_start, p.target.flash_end)
        )),
        Err(e) => {
            let note = layout_note(match &e {
                KError::Layout { assumption, .. } => Some(*assumption),
                _ => None,
            });
            let r = abort(&mut c);
            return Err(Failure::failed(format!(
                "refused before writing: the read-back check of the blocks at {:#010x} and {last:#010x} failed ({e}). \
                 Nothing was written; {r}.{note} {again}",
                info.app_start
            )));
        }
    }
    env.say(&format!(
        "writing {} bytes ({total} blocks of {block}) to {:#010x}, then reading every block back",
        img.len(),
        info.app_start
    ));
    let r = {
        let env_ro: &dyn Env = env;
        transfer(
            &mut c,
            info.app_start,
            block,
            img,
            &mut || env_ro.interrupted(),
            &mut |ph, d, t| env_ro.progress(ph, d, t),
        )
    };
    let st = c.stats;
    match r {
        Ok(()) => {
            env.say(&format!(
                "written and read back {total} blocks ({} resends, {} NACKs); COMPLETE acknowledged: the new image starts \
                 (the come-back check proves the write)",
                st.resends, st.nacks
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
                    Failure::failed(format!(
                        "{head} before the first block: nothing was written, {name}'s old image is intact; {r}"
                    ))
                }
                Stage::Writing { done: 0, .. } if e.assumption().is_some() => {
                    in_bootloader(format!(
                        "{head} at the first block ({}): Katapult took the block and erased the first page at {:#010x} \
                     (and may have written it), so {name} has NO runnable application and waits in Katapult on {at}; \
                     the bootloader itself is intact. COMPLETE was not sent.{note} Running the flash again will fail the \
                     same way until then. {again}",
                        e.why, info.app_start
                    ))
                }
                Stage::Writing { done, total } => in_bootloader(format!(
                    "{head} at block {} of {total}, address {:#010x} ({}): {name} holds a PARTIAL image and waits in \
                     Katapult on {at}; the bootloader itself is intact. It will not run a usable image until flashed \
                     again.{note} {again}",
                    done + 1,
                    info.app_start as usize + done * block,
                    e.why
                )),
                Stage::Verifying => in_bootloader(format!(
                    "{head} while reading the image back ({}): every block was written but not every block was checked; \
                     {name} waits in Katapult on {at}, not started (COMPLETE was not sent).{note} {again}",
                    e.why
                )),
                Stage::Mismatch { addr } => in_bootloader(format!(
                    "VERIFY FAILED: the block at {addr:#010x} reads back different from the image. {name} holds a damaged image \
                     and waits in Katapult on {at}, not started; if it fails the same way, the flash may be worn or \
                     the bootloader is not the one expected. {again}"
                )),
                Stage::Completing => {
                    // The bootloader resets right after its reply, so the
                    // reply can be lost with the USB device; whether the
                    // new image started is what the come-back check sees.
                    env.say(&format!(
                        "written and read back {total} blocks; COMPLETE was not acknowledged ({}): checking whether the new image started",
                        e.why
                    ));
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
    }
}
