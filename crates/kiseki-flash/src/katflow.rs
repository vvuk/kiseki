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
use crate::katapult::client::{Client, Port, Stage, transfer};
use crate::katapult::proto::ConnectInfo;
use crate::{ExitKind, Failure, FlashPlan};
use std::path::{Path, PathBuf};

fn in_bootloader(m: impl Into<String>) -> Failure {
    Failure {
        kind: ExitKind::InBootloader,
        message: m.into(),
    }
}

/// The image as Katapult writes it, checked before anything is touched.
pub(crate) fn load_image(p: &FlashPlan, env: &mut dyn Env) -> Result<Vec<u8>, Failure> {
    let t = &p.target;
    let elf = env.read_image(&t.elf).map_err(|e| {
        Failure::refused(format!("cannot read the image: {e}. Nothing was touched"))
    })?;
    let img = crate::image::flat_binary(&elf, t.app_start, t.flash_end)
        .map_err(|e| Failure::refused(format!("{}: {e}. Nothing was touched", t.elf.display())))?;
    Ok(img)
}

/// The largest block a frame can carry with its address (N <= 30 words).
pub const MAX_BLOCK: u32 = 116;

/// Whether Katapult's MCU string names the board file's chip family: the
/// chip name up to its family and line (`STM32G0B1RE` -> `stm32g0b1`),
/// lower case, must occur in the string with everything but letters and
/// digits removed.
pub fn mcu_matches(chip: &str, reported: &str) -> bool {
    let want: String = chip.to_ascii_lowercase().chars().take(9).collect();
    let got: String = reported
        .to_ascii_lowercase()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    !want.is_empty() && got.contains(&want)
}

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

/// The confirmation before the reset (slice 1's rule).
fn confirm(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    what: &str,
    reasons: &[String],
) -> Result<(), Failure> {
    let q = format!("Flash {name} through Katapult ({what}) now (it resets)?");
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
            env.touch_1200(&shown).map_err(|e| {
                Failure::refused(format!(
                    "{name}: the 1200-baud touch failed ({e}). Nothing was reset"
                ))
            })?;
        }
        let node = wait_for_katapult(p, env, &name, &usb)?;
        let port = env.open_katapult(&node).map_err(|e| {
            in_bootloader(format!(
                "{name} is in Katapult on {} (USB {usb}) but it cannot be opened ({e}); its old image is intact. \
                 Recover: run the flash again with --port {}, or power-cycle the board to start the old image",
                node.display(),
                node.display()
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
         It is written because --port names it",
        usb.as_deref().map(|u| format!(" on USB {u}")).unwrap_or_default()
    ));
    confirm(p, env, &name, port, &[])?;
    env.hold_interrupts(true);
    let r = (|| {
        let kp = env
            .open_katapult(&node)
            .map_err(|e| Failure::refused(format!("{port}: {e}. Nothing was sent")))?;
        let usb_shown = usb.clone().unwrap_or_else(|| "?".into());
        write(p, env, &name, kp, img, &node, &usb_shown)?;
        come_back(p, env, &name, &new_id, usb.as_deref(), None)
    })();
    env.hold_interrupts(false);
    r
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
                 image (the reset did not reach Katapult) or waits in a bootloader with other USB ids; check with `kiseki-cli devices`, \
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

/// CONNECT, check, write, verify, COMPLETE.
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
    let mut c = Client::new(port, env.clock());
    let again = format!(
        "Recover: run the flash again with --port {} while it waits (after a reset or power cycle reach Katapult by its double reset or button)",
        node.display()
    );
    let info = c.connect().map_err(|e| {
        in_bootloader(format!(
            "Katapult on {at} does not answer CONNECT ({e}); nothing was written, {name}'s old image is intact. {again}, \
             or power-cycle to start the old image"
        ))
    })?;
    env.say(&format!(
        "Katapult on {at}: MCU `{}`, application at {:#010x}, block {} bytes, version `{}`",
        info.mcu, info.app_start, info.block_size, info.version
    ));
    let abort = |c: &mut Client<Box<dyn Port>>| match c.complete() {
        Ok(()) => "COMPLETE was sent: the old image starts again".to_string(),
        Err(e) => format!(
            "COMPLETE failed ({e}): it waits in Katapult; power-cycle to start the old image"
        ),
    };
    if let Err(why) = check_connect(p, &info) {
        let r = abort(&mut c);
        return Err(Failure::failed(format!(
            "refused before writing: {why}. Nothing was written; {r}"
        )));
    }
    let block = info.block_size as usize;
    let total = img.len().div_ceil(block);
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
            &mut |_, _| {},
        )
    };
    let st = c.stats;
    match r {
        Ok(()) => {
            env.say(&format!(
                "written and verified {total} blocks ({} resends, {} NACKs); COMPLETE acknowledged: the new image starts",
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
            Err(match e.stage {
                Stage::BeforeWrite => {
                    let r = abort(&mut c);
                    Failure::failed(format!(
                        "{head} before the first block: nothing was written, {name}'s old image is intact; {r}"
                    ))
                }
                Stage::Writing { done, total } => in_bootloader(format!(
                    "{head} at block {} of {total} ({}): {name} holds a PARTIAL image and waits in Katapult on {at}; \
                     the bootloader itself is intact. It will not run a usable image until flashed again. {again}",
                    done + 1,
                    e.why
                )),
                Stage::Verifying => in_bootloader(format!(
                    "{head} while reading the image back ({}): every block was written but not every block was checked; \
                     {name} waits in Katapult on {at}, not started. {again}",
                    e.why
                )),
                Stage::Mismatch { addr } => in_bootloader(format!(
                    "VERIFY FAILED: the block at {addr:#010x} reads back different from the image. {name} holds a damaged image \
                     and waits in Katapult on {at}, not started. {again}; if it fails the same way, the flash may be worn or \
                     the bootloader is not the one expected"
                )),
                Stage::Completing => {
                    // The bootloader resets right after its reply, so the
                    // reply can be lost with the USB device; whether the
                    // new image started is what the come-back check sees.
                    env.say(&format!(
                        "written and verified {total} blocks; COMPLETE was not acknowledged ({}): checking whether the new image started",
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
        assert!(!mcu_matches("STM32G0B1RE", "stm32f446xx"));
        assert!(!mcu_matches("STM32G0B1RE", ""));
        assert!(mcu_matches("RP2040", "rp2040"));
    }
}
