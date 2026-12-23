// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The flash sequence (proposal sections 4.1 to 4.4) for the probe-rs
//! method.

use crate::env::{BoardState, Env};
use crate::{Failure, Finding, FlashPlan, Method, probe};
use kiseki_link::owner::{self, Claim, OwnershipError};
use kiseki_proto::SCHEMA_HASH;
use kiseki_term::Message;
use std::path::{Path, PathBuf};

/// The identity locks of a run: the new id and the previous one.
pub(crate) fn identity_claims(p: &FlashPlan) -> Vec<Claim> {
    let mut v = Vec::new();
    // Not looked for on its link (`run --dead-board` on a CAN or UART
    // link, or without an id): no claim names it (a CAN claim needs the
    // interface, which `debug-run` does not take).
    if matches!(p.finding, Finding::ProbeOnly { .. }) {
        return v;
    }
    let can = match (p.target.link, p.can_interface()) {
        (crate::LinkClass::Can, Some(i)) => {
            // The interface for the whole run: no other Kiseki host on
            // the bus while its devices are brought up, reset and flashed.
            v.push(Claim::Can(i.to_string()));
            Some(i.to_string())
        }
        _ => None,
    };
    for id in [&p.target.id, &p.target.previous_id].into_iter().flatten() {
        let c = match &can {
            Some(i) => Claim::CanDevice {
                interface: i.clone(),
                id: id.clone(),
            },
            None => Claim::UsbId(id.clone()),
        };
        if !v.contains(&c) {
            v.push(c);
        }
    }
    v
}

/// `pid N, program` as an owner recorded it, as `program (pid N)`.
fn holder(owner: &Option<String>) -> String {
    match owner.as_deref() {
        Some(o) => match o.strip_prefix("pid ").and_then(|r| r.split_once(", ")) {
            Some((pid, prog)) => format!("{prog} (pid {pid})"),
            None => o.to_string(),
        },
        None => "another Kiseki process (owner unknown)".into(),
    }
}

pub(crate) fn owned(name: &str, e: &OwnershipError) -> Failure {
    match e {
        OwnershipError::InUse { owner, .. } => Failure::refused(
            Message::error(format!("{name} is owned by {}", holder(owner)))
                .help("stop it (systemctl stop kiseki, or that ks-printer or ks-device run)"),
        ),
        e => Failure::refused(format!("{name}: {e}")),
    }
}

/// Whether an open failure says another process holds the serial port:
/// `EBUSY` from the exclusive open (`TIOCEXCL`, such as another firmware's
/// host), or another process's `flock` on it (serialport's "Unable to
/// acquire exclusive lock on serial port").
pub(crate) fn held_by_another(e: &str) -> bool {
    let e = e.to_ascii_lowercase();
    e.contains("busy") || e.contains("exclusive lock")
}

/// The refusal of a serial port another process holds: nothing is sent,
/// nothing is tried harder (K-929).
pub(crate) fn port_held(name: &str, e: &str) -> Failure {
    Failure::refused(
        Message::error(format!(
            "{name}: {e}: another process holds the port, nothing was sent"
        ))
        .help("stop the program that uses it (another firmware's host such as Klipper, a serial terminal, ModemManager), then run this again"),
    )
}

/// What is known of the board before the flash.
pub(crate) enum Known {
    State(BoardState),
    Unknown(String),
}

/// The names of the Kiseki USB devices found, for a list block.
pub(crate) fn id_list(devs: &[(String, PathBuf)]) -> Vec<String> {
    devs.iter().map(|(i, _)| i.clone()).collect()
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub(crate) fn motors(v: &[u8]) -> String {
    v.iter().map(u8::to_string).collect::<Vec<_>>().join(", ")
}

/// Run the plan. `Ok` is the success line, printed only after the device
/// answered under its new id with this run's build hash.
pub fn flash(p: &FlashPlan, env: &mut dyn Env) -> Result<String, Failure> {
    if p.request.backup.is_some() {
        // `backup()` asks about existing files and probes the directory first.
        return Err(Failure::refused(
            "a backup request runs through `backup()`, not `flash()`",
        ));
    }
    if p.request.restore.is_some() {
        return Err(Failure::refused(
            "a restore request runs through `restore()`, not `flash()`",
        ));
    }
    run(p, env, false)
}

/// Every check [`flash`] makes before its confirmation, then stop: nothing
/// is asked, the board is not reset and nothing is written (K-735: every
/// device of a config is checked before the first one is written). The
/// image is read and checked, the identity locks are taken (and released
/// at the end), the board is found, Identified, its build hash compared
/// and its state read, and the method's own checks before its question
/// run (probe-rs: the probe chosen and the chip UID read through it;
/// Katapult and the RP2040 ROM: the USB port path and the schema; Katapult
/// on CAN: the discovery bring-up, the chip id and the Katapult query). A
/// refusal is the one [`flash`] gives; so is the refusal of what would
/// need a confirmation with no terminal to ask. `Ok` is a line saying the
/// checks passed. [`flash`] makes every check again right before its write.
/// A board named by `--port`, `--usb-path`, `--uf2-dir` or `--katapult-uuid`
/// (already in a bootloader) is not pre-checked: refused. A pre-check
/// during which the user interrupted the run (a signal counted while a
/// tool such as `probe-rs read` ran) is refused: an interrupted read never
/// counts as passed.
pub fn precheck(p: &FlashPlan, env: &mut dyn Env) -> Result<String, Failure> {
    let r = run(p, env, true)?;
    if env.interrupted() {
        return Err(Failure::refused(format!(
            "interrupted during the checks of {}",
            p.name()
        )));
    }
    Ok(r)
}

/// A signal counted while a tool ran (the probe's UID read, `probe-rs
/// list`; in a run of every device, any earlier tool): the user asked to
/// stop, so the flow stops before its question and before the first step
/// that changes the board, with nothing touched (K-776).
pub(crate) fn stop_if_interrupted(env: &dyn Env, name: &str) -> Result<(), Failure> {
    if env.interrupted() {
        return Err(Failure::refused(format!(
            "interrupted: {name} was not reset and nothing was written"
        )));
    }
    Ok(())
}

/// The line of a passed [`precheck`].
pub(crate) fn prechecked(name: &str) -> String {
    format!("{name}: checks passed, nothing written")
}

/// [`precheck`] of a board named in its bootloader: refused.
pub(crate) fn not_prechecked(name: &str, how: &str) -> Failure {
    Failure::refused(format!(
        "{name} is named by {how}: a board already in its bootloader is flashed alone (--device)"
    ))
}

/// [`flash`], or with `check` [`precheck`].
pub(crate) fn run(p: &FlashPlan, env: &mut dyn Env, check: bool) -> Result<String, Failure> {
    let name = p.name();
    let t = &p.target;
    let req = &p.request;
    // The image file is read once, here: what is checked below is what
    // every method writes (Katapult and the RP2040 ROM from these bytes,
    // probe-rs from a private copy of them), whatever happens to the file
    // afterwards. probe-rs with an image this run built reads the build
    // output itself, but on an STM32H750 the image is read here too, for
    // where it ends (K-646).
    let h750_probe = p.method == Method::ProbeRs && crate::probe_rs_map_limited(t);
    // A backup (`ks-fw backup`) writes no image, a restore the backup's
    // bytes: none is read. What either refuses from the plan alone comes
    // first, in the pre-check too (a whole printer's run refuses it before
    // the first device is touched).
    if req.backup.is_some() {
        crate::backup::check_plan(p)?;
    }
    if let Some(spec) = &req.restore {
        crate::restore::check_plan(p, env, spec, check)?;
    }
    let backup = req.no_image();
    let read = !backup
        && (t.prebuilt || h750_probe || matches!(p.method, Method::Katapult | Method::Rp2040Rom));
    let elf = if read {
        Some(
            env.read_image(&t.elf)
                .map_err(|e| Failure::refused(format!("cannot read the image: {e}")))?,
        )
    } else {
        None
    };
    let elf = elf.as_deref();
    // A prebuilt image: its build identity before anything is touched. One
    // whose hash differs from the config's in an allowed way (a different
    // config hash; a flag) is the image written: the checks below and the
    // come-back check take its hash.
    let with_elf_hash;
    let p = match elf.filter(|_| t.prebuilt) {
        Some(bytes) => {
            let (h, note) = crate::check_prebuilt(t, bytes, req)?;
            if let Some(n) = note {
                env.line(&n);
            }
            if h == t.build_hash {
                p
            } else {
                let mut q = p.clone();
                q.target.build_hash = h;
                with_elf_hash = q;
                &with_elf_hash
            }
        }
        None => p,
    };
    // K-475: the image id the board must come back with, from the bytes
    // written (probe-rs with a built image: the build output it reads
    // next). An image without a known id (older than the image id, not
    // stamped by `ks-fw build`, or unreadable) is not checked, and the
    // come-back says so ([`image_id_check`]); a prebuilt
    // image with a malformed `IMAGE_ID` static cannot be a `ks-fw` image
    // and is refused. A file that cannot be read here leaves it unchecked
    // (probe-rs reports the file itself).
    let with_image_id;
    let read_back;
    let bytes = match elf {
        Some(b) => Some(b),
        None if backup => None,
        None => {
            read_back = env.read_image(&p.target.elf).ok();
            read_back.as_deref()
        }
    };
    let want_id = match bytes.map(crate::image::image_id) {
        Some(Ok(id)) => id.filter(|i| i.known().is_some()),
        Some(Err(e)) if t.prebuilt => {
            return Err(Failure::refused(
                Message::error(format!(
                    "{}: its image id static is malformed ({e}): not an image built by `ks-fw`",
                    t.elf.display()
                ))
                .help("--elf takes an image built by `ks-fw`; rebuild it"),
            ));
        }
        _ => None,
    };
    let p = if want_id.is_some() {
        let mut q = p.clone();
        q.image_id = want_id;
        with_image_id = q;
        &with_image_id
    } else {
        p
    };
    let t = &p.target;
    // probe-rs on an STM32H750: an image that starts inside the flash
    // probe-rs knows must end inside it too (K-646).
    if h750_probe && let Some(b) = elf {
        let flat = crate::image::flat_binary(b, t.app_start, t.flash_end)
            .map_err(|e| Failure::refused(format!("{}: {e}", t.elf.display())))?;
        if let Some(e) = crate::ends_beyond_probe_rs_map(t, flat.len(), req.run) {
            return Err(Failure::refused(e));
        }
    }
    // Katapult: the image is checked before anything is touched.
    let image = match (p.method, elf) {
        (Method::Katapult, Some(b)) => Some(crate::katflow::load_image(p, b)?),
        (Method::Katapult, None) if backup => Some(
            req.restore
                .as_ref()
                .map(|s| s.data.clone())
                .unwrap_or_default(),
        ),
        _ => None,
    };
    // RP2040: the flash pages (and the UF2 file) before anything is touched.
    let rp = match (p.method, elf) {
        (Method::Rp2040Rom, Some(b)) => Some(crate::rpflow::load(p, b)?),
        _ => None,
    };
    if let (Method::Katapult, crate::LinkClass::Can, Some(img)) = (p.method, t.link, &image) {
        return crate::canflow::flash(p, env, img, check);
    }
    if let (Method::Katapult, crate::LinkClass::Uart, Some(img)) = (p.method, t.link, &image) {
        return crate::uartflow::flash(p, env, img, check);
    }
    if let Some(sel) = &req.probe
        && !probe::valid_selector(sel)
    {
        return Err(Failure::refused(format!(
            "--probe {sel}: expected VID:PID or VID:PID:SERIAL (hex ids, as `probe-rs list` shows them)"
        )));
    }

    // 4.2: the identity locks, old and new id, for the whole run.
    let _locks = owner::claim_all(&identity_claims(p)).map_err(|e| owned(&name, &e))?;

    // An RP2040 already in its ROM bootloader, named by --usb-path or by
    // its mounted drive (proposal 4.1 case 3).
    if let Some(img) = &rp {
        if let Some(dir) = &req.uf2_dir {
            if check {
                return Err(not_prechecked(&name, "--uf2-dir"));
            }
            return crate::rpflow::uf2_dir(p, env, img, dir);
        }
        if let Some(u) = &req.usb_path {
            if check {
                return Err(not_prechecked(&name, "--usb-path"));
            }
            return crate::rpflow::already_in(p, env, img, u);
        }
    }

    // A board already in Katapult, named by --port (proposal 4.1 case 3).
    if let (Some(img), Finding::Port(port)) = (&image, &p.finding)
        && env.is_katapult(Path::new(port))
    {
        if check {
            return Err(not_prechecked(&name, "--port"));
        }
        return crate::katflow::already_in(p, env, port, img);
    }

    // 4.1: find it.
    let path: Option<PathBuf> = match &p.finding {
        Finding::Can { .. } | Finding::KatapultUuid { .. } => {
            return Err(Failure::refused(format!(
                "{name}: a CAN device is flashed only by the katapult method"
            )));
        }
        Finding::Port(port) => {
            env.heading(&name, port);
            Some(PathBuf::from(port))
        }
        Finding::ProbeOnly { why } => {
            env.heading(&name, &format!("debug probe only ({why})"));
            env.notice("--dead-board: nothing is asked over the link");
            None
        }
        Finding::ById { id, previous } => {
            let devs = env.usb_devices();
            if let Some((_, path)) = devs.iter().find(|(i, _)| i == id) {
                env.heading(&name, &path.display().to_string());
                Some(path.clone())
            } else if let Some((prev, path)) = previous
                .as_ref()
                .and_then(|pr| devs.iter().find(|(i, _)| i == pr))
            {
                env.heading(&name, &path.display().to_string());
                env.notice(&format!(
                    "Found under its previous id `{prev}`, comes back as `{id}`"
                ));
                Some(path.clone())
            } else if req.dead_board {
                env.heading(&name, &format!("debug probe only (`{id}` not on USB)"));
                env.notice("--dead-board: nothing is asked over the link");
                None
            } else {
                let seen = id_list(&devs);
                let help = if p.method == Method::Rp2040Rom {
                    "an RP2040 in its ROM bootloader is written only when named: --usb-path <its USB port path>"
                } else if p.method == Method::Katapult {
                    "a board that runs other firmware (Klipper) or waits in Katapult is named with --port <its serial node>"
                } else {
                    "--dead-board flashes a board that runs no Kiseki image, through the debug probe (state and identity unknown)"
                };
                return Err(Failure::refused(
                    Message::error(format!(
                        "{name}: no Kiseki USB device `{id}`{}",
                        previous
                            .as_ref()
                            .map(|pr| format!(" or `{pr}`"))
                            .unwrap_or_default(),
                    ))
                    .help(help)
                    .list("Kiseki USB devices", seen),
                ));
            }
        }
    };

    // 4.3: Identify and the state, then close the port.
    let mut usb_before: Option<String> = None;
    let mut answered_id: Option<String> = None;
    let mut answered: Option<kiseki_proto::Identity> = None;
    let mut schema_ok = false;
    let mut no_identify = false;
    let known = match (&path, &p.finding) {
        (None, Finding::ProbeOnly { .. }) => {
            Known::Unknown("the board is not looked for on its link".into())
        }
        (None, _) => Known::Unknown("the board was not found on its link".into()),
        (Some(path), _) => {
            usb_before = env.usb_path(path);
            let shown = path.display().to_string();
            match env.open(&shown) {
                Err(e) if e.contains("in use by another Kiseki process") => {
                    return Err(Failure::refused(format!("{name}: {e}")));
                }
                Err(e) if req.dead_board => {
                    Known::Unknown(format!("{shown} cannot be opened ({e})"))
                }
                Err(e) if p.method == Method::Katapult && held_by_another(&e) => {
                    return Err(port_held(&name, &e));
                }
                // --dead-board is refused for the katapult method.
                Err(e) if p.method == Method::Katapult => {
                    return Err(Failure::refused(
                        Message::error(format!("{name}: {e}: nothing was sent")).help(
                            "`Permission denied`: check the udev rule and the `dialout` group (docs/user/05-flashing.md)",
                        ),
                    ));
                }
                Err(e) => {
                    return Err(Failure::refused(
                        Message::error(format!("{name}: {e}"))
                            .help("--dead-board flashes a board that does not answer"),
                    ));
                }
                Ok(mut s) => match s.identify() {
                    Err(e) if req.dead_board => {
                        Known::Unknown(format!("{shown} does not answer Identify ({e})"))
                    }
                    // Neither Kiseki nor Katapult (a Katapult node named
                    // by --port was taken above): other firmware (Klipper)
                    // on a --port, or, found by its Kiseki id, a Kiseki
                    // image that hangs. The katapult method resets it by
                    // the 1200-baud touch (K-929, user decisions
                    // 2026-12-16), its state unknown and its identity not
                    // checked (`katflow::run`). Only a board's own USB
                    // (cdc_acm): Katapult cannot appear behind a
                    // USB-to-UART adapter, whose DTR may reset the board
                    // behind it.
                    Err(e) if p.method == Method::Katapult => {
                        let driver = env.tty_driver(path);
                        if driver.as_deref() != Some("cdc_acm") {
                            return Err(Failure::refused(
                                Message::error(format!(
                                    "{name}: {shown} does not answer Identify ({e}) and is not the board's own USB \
                                     serial port (driver {}, not cdc_acm): a USB serial adapter, where Katapult cannot \
                                     appear; the 1200-baud touch is not sent, nothing was sent but the Identify",
                                    driver.as_deref().map_or("unknown".into(), |d| format!("`{d}`"))
                                ))
                                .help("enter Katapult by hand (docs/user/05-flashing.md, \"First flash from other firmware\") \
                                       and name its port with --port, or flash the board through a debug probe"),
                            ));
                        }
                        no_identify = true;
                        Known::Unknown(if matches!(p.finding, Finding::ById { .. }) {
                            format!(
                                "{shown} has its Kiseki id but does not answer Identify ({e}): its image may hang"
                            )
                        } else {
                            format!(
                                "{shown} does not answer Identify ({e}): it does not run Kiseki (other firmware?)"
                            )
                        })
                    }
                    Err(e) => {
                        return Err(Failure::refused(
                            Message::error(format!("{name} does not answer Identify ({e})"))
                                .help("--dead-board flashes a board that runs no Kiseki image, through the debug probe"),
                        ));
                    }
                    Ok(ident) => {
                        let got = ident.device_id.to_string();
                        if let Some(id) = &t.id
                            && got != *id
                            && t.previous_id.as_deref() != Some(got.as_str())
                        {
                            return Err(Failure::refused(format!(
                                "the device on {shown} is `{got}`, not {name} (`{id}`{})",
                                t.previous_id
                                    .as_ref()
                                    .map(|pr| format!(" or `{pr}`"))
                                    .unwrap_or_default()
                            )));
                        }
                        let l = format!(
                            "Found Kiseki image `{got}`{}, build hash {}",
                            usb_before
                                .as_ref()
                                .map(|u| format!(" on USB {u}"))
                                .unwrap_or_default(),
                            kiseki_term::bold(format!("{:#018x}", ident.build_hash))
                        );
                        env.line(&l);
                        // The image against the one the board runs (K-622);
                        // a backup writes no image.
                        match crate::firmware_change(
                            t.build_hash,
                            "the image is for",
                            &t.board,
                            ident.build_hash,
                            "the board runs",
                            req,
                        ) {
                            _ if backup => {}
                            Ok(Some(n)) => env.notice(&n),
                            Ok(None) => {}
                            Err(why) => {
                                return Err(Failure::refused((*why).prefixed(&name)));
                            }
                        }
                        answered = Some(ident);
                        answered_id = Some(got);
                        schema_ok = ident.schema_hash == SCHEMA_HASH;
                        if schema_ok {
                            match s.read_state() {
                                Ok(st) => Known::State(st),
                                Err(e) => {
                                    Known::Unknown(format!("its state could not be read ({e})"))
                                }
                            }
                        } else {
                            Known::Unknown(format!(
                                "its image has another schema ({:#018x}, this host {SCHEMA_HASH:#018x}): its state cannot be read",
                                ident.schema_hash
                            ))
                        }
                    }
                },
            }
        }
    };

    let new_id = match p.new_id.clone().or_else(|| answered_id.clone()) {
        Some(i) => i,
        // `debug-run` has no come-back check: nothing waits for an id; a
        // backup's checks what the board ran.
        None if req.run || backup => "<no id: not checked>".into(),
        None => {
            return Err(Failure::refused(format!(
                "{name}: no device id in the image and no answer from the board: nothing could be checked after the flash"
            )));
        }
    };

    let (confirm, unknown_state) = check_known(p, env, &name, &known)?;

    let pre = Pre {
        name,
        path,
        usb_before,
        answered_id,
        answered,
        new_id,
        known,
        confirm,
        unknown_state,
        schema_ok,
        no_identify,
        check,
    };
    match (p.method, image, rp) {
        (Method::Katapult, Some(img), _) => crate::katflow::run(p, env, pre, &img),
        (Method::Rp2040Rom, _, Some(img)) => crate::rpflow::run(p, env, pre, &img),
        _ => probe_rest(p, env, pre, elf.filter(|_| t.prebuilt)),
    }
}

/// The common state checks before the bootloader request or the write
/// (proposal 4.3): refusals, warnings, and what must still be confirmed
/// (with whether the state is unknown).
pub(crate) fn check_known(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    known: &Known,
) -> Result<(Vec<String>, bool), Failure> {
    let req = &p.request;
    // What must be confirmed before the write: (reason, how a flag answers it).
    let mut confirm: Vec<String> = Vec::new();
    let mut unknown_state = false;
    match known {
        Known::State(st) => {
            // A chip-suffixed image comes back under the id this chip gives:
            // the wrong board is refused first.
            crate::chip_suffix_mismatch(
                &p.target,
                st.uid_hash.and_then(kiseki_proto::identity::chip_suffix),
                "its chip id's hash, kiseki/describe uid_hash",
            )?;
            if !st.moving.is_empty() {
                return Err(Failure::refused(
                    Message::error(format!(
                        "{name} is moving (motor {}): a moving board is never reset, whatever the flags",
                        motors(&st.moving)
                    ))
                    .help("let it finish or stop it, then run this again"),
                ));
            }
            if !st.enabled.is_empty() {
                let what = format!("motor {} is enabled and holding", motors(&st.enabled));
                if !req.force_release {
                    return Err(Failure::refused(
                        Message::error(format!("{name}: {what}"))
                        .help("release the drivers (they also release at the board's host-loss timeout once no host talks to it; this tool's reads do not count), or add --force-release"),
                    ));
                }
                env.notice(&format!("{name}: {what} (--force-release)"));
            }
        }
        Known::Unknown(why) => {
            unknown_state = true;
            // Said once: here when a flag accepts it, else with the question
            // (or in the refusal).
            let unknown = format!("the state of '{name}' is unknown: {why}");
            if req.accept_unknown_state {
                env.notice(&unknown);
                env.notice("--accept-unknown-state: continuing");
            } else if !env.interactive() {
                // Refused before the probe is touched at all. With the
                // state unknown the UID was not read either, so the
                // probe's identity cannot be checked: name every flag the
                // run needs, not one per refusal.
                let identity = if p.method == Method::ProbeRs && !(req.yes && req.probe.is_some()) {
                    " --probe VID:PID:SERIAL --yes".to_string()
                } else if p.method == Method::Katapult && !(req.yes && req.port.is_some()) {
                    // Only a board that did not answer Identify gets here
                    // on the katapult method: its identity is not checked
                    // either (K-929).
                    format!(
                        " --port {} --yes",
                        req.port.as_deref().unwrap_or("<its serial node>")
                    )
                } else {
                    String::new()
                };
                return Err(Failure::refused(
                    Message::error(format!(
                        "{name}: state unknown ({why}) and no terminal to ask (--force-release and --yes do not accept an unknown state)"
                    ))
                    .help(format!(
                        "run it on a terminal, or with --accept-unknown-state{identity}"
                    )),
                ));
            } else {
                confirm.push(unknown);
            }
        }
    }

    Ok((confirm, unknown_state))
}

/// Methods that reach the bootloader through the firmware's own request,
/// which cuts the heaters before the reset.
fn enters_bootloader(m: Method) -> bool {
    matches!(m, Method::Katapult | Method::Rp2040Rom)
}

/// What the common part of the flow found out, for the method's part.
pub(crate) struct Pre {
    pub(crate) name: String,
    pub(crate) path: Option<PathBuf>,
    pub(crate) usb_before: Option<String>,
    pub(crate) answered_id: Option<String>,
    /// What the board answered Identify with, when it did.
    pub(crate) answered: Option<kiseki_proto::Identity>,
    pub(crate) new_id: String,
    pub(crate) known: Known,
    pub(crate) confirm: Vec<String>,
    pub(crate) unknown_state: bool,
    pub(crate) schema_ok: bool,
    /// The port opened but did not answer Identify (katapult method only):
    /// other firmware, reset by the 1200-baud touch (K-929).
    pub(crate) no_identify: bool,
    /// [`precheck`]: the method's part stops before its confirmation.
    pub(crate) check: bool,
}

/// `prebuilt`: a prebuilt image's checked bytes; probe-rs is given a
/// private copy of them in place of the plan's ELF path, made just before
/// the download (so no copy exists while the run waits at a confirmation).
fn probe_rest(
    p: &FlashPlan,
    env: &mut dyn Env,
    pre: Pre,
    prebuilt: Option<&[u8]>,
) -> Result<String, Failure> {
    let Pre {
        name,
        path,
        usb_before,
        answered_id,
        new_id,
        known,
        mut confirm,
        unknown_state,
        check,
        ..
    } = pre;
    let t = &p.target;
    let req = &p.request;
    // 2.1: exactly one probe (or the one named); chip from the board file.
    let probes = match env.capture(&probe::list_command(), p.timeouts.short_tool) {
        Ok((Some(0), out)) => probe::parse_list(&out),
        Ok((code, _)) => {
            return Err(Failure::refused(format!(
                "`probe-rs list` failed ({})",
                code.map_or("killed".into(), |c| format!("exit {c}"))
            )));
        }
        Err(e) => {
            return Err(Failure::refused(
                Message::error(e).help("is probe-rs installed and on PATH (fw/README.md)?"),
            ));
        }
    };
    let list =
        |v: &[&probe::ProbeEntry]| -> Vec<String> { v.iter().map(|e| e.line.clone()).collect() };
    let all: Vec<&probe::ProbeEntry> = probes.iter().collect();
    let chosen: Vec<&probe::ProbeEntry> = match &req.probe {
        Some(sel) => all
            .iter()
            .copied()
            .filter(|e| probe::matches(sel, e))
            .collect(),
        None => all.clone(),
    };
    let entry = match (chosen.as_slice(), &req.probe) {
        ([e], _) => *e,
        ([], None) => {
            return Err(Failure::refused(
                Message::error("no debug probe found")
                    .help("connect the probe to the board's SWD header"),
            ));
        }
        ([], Some(sel)) => {
            return Err(Failure::refused(
                Message::error(format!("no debug probe matches --probe {sel}"))
                    .list("Debug probes", list(&all)),
            ));
        }
        (_, sel) => {
            return Err(Failure::refused(
                Message::error(format!(
                    "{} debug probes {}",
                    chosen.len(),
                    sel.as_ref()
                        .map_or("are attached".into(), |s| format!("match --probe {s}"))
                ))
                .help(format!(
                    "a probe says nothing about which board it is wired to: name the one wired to {name} with --probe VID:PID:SERIAL"
                ))
                .list("Debug probes", list(&chosen)),
            ));
        }
    };
    // Every later call names this probe in full.
    let Some(sel) = entry.selector.clone() else {
        return Err(Failure::refused(format!(
            "cannot tell the VID:PID of the probe `probe-rs list` shows ({}): the later calls could not name it",
            entry.line
        )));
    };

    // The identity check: the chip behind the probe must be the board
    // whose state was read.
    let checked = match (&path, &answered_id) {
        (Some(pth), Some(id)) => format!(
            "{name} `{id}` on {}{}",
            pth.display(),
            usb_before
                .as_ref()
                .map(|u| format!(" (USB {u})"))
                .unwrap_or_default()
        ),
        _ => format!("nothing: {name} did not answer on its link"),
    };
    let reported = match &known {
        Known::State(st) => st.uid_hash,
        Known::Unknown(_) => None,
    };
    // A chip-suffixed image comes back under the id the chip behind the
    // probe gives. With nothing reported over the link (the state is
    // unknown) that chip is still read, and the wrong one refused before
    // anything is written (ksk-mxnz review finding 3).
    if reported.is_none()
        && t.chip_suffix
        && let Some(addr) = p.uid_address()
    {
        match read_probe_uid(p, env, &sel, addr) {
            Ok(uid) => {
                let h = kiseki_proto::identity::uid_hash(&uid);
                crate::chip_suffix_mismatch(
                    t,
                    kiseki_proto::identity::chip_suffix(h),
                    &format!("UID {} read through the debug probe {sel}", hex(&uid)),
                )?;
                env.line(&format!(
                    "Chip suffix: the chip behind the probe gives `{new_id}`"
                ));
            }
            Err(e) => env.notice(&format!(
                    "Chip suffix not checked ({e}): another board of this kind comes back under another id"
                ),
            ),
        }
    }
    let identity: Result<u64, String> = match (reported, p.uid_address()) {
        (_, None) => Err(format!(
            "{} has no memory-mapped unique ID the probe could read",
            t.chip
        )),
        (None, _) if answered_id.is_none() => Err("the board did not answer on its link".into()),
        (None, _) => Err(match &known {
            Known::Unknown(_) => "the board's state (with its UID) could not be read".into(),
            Known::State(_) => "the board reported no unique ID".into(),
        }),
        (Some(want), Some(addr)) => match read_probe_uid(p, env, &sel, addr) {
            Ok(uid) => {
                let got = kiseki_proto::identity::uid_hash(&uid);
                if got != want {
                    return Err(Failure::refused(
                        Message::error(format!(
                            "the debug probe {sel} is not wired to {name}: the chip behind it has UID {} (default id `{}`), \
                             {name} reported UID hash {want:#018x}",
                            hex(&uid),
                            kiseki_proto::identity::derive_device_id(&uid)
                        ))
                        .help(format!(
                            "wire the probe to {name}'s SWD header, or name the right one with --probe"
                        )),
                    ));
                }
                Ok(got)
            }
            Err(e) => Err(e),
        },
    };

    env.gap();
    let l = format!(
        "Debug probe: {} ({})",
        kiseki_term::bold(&entry.line),
        t.probe_chip()
    );
    env.line(&l);
    // The probe's question below is asked by the run only.
    let state_reasons = confirm.len();
    match &identity {
        Ok(_) => env.line(&format!("Identity checked: the chip behind it is {name}")),
        Err(why) => {
            env.notice(&format!("Identity not checked: {why}"));
            env.notice(&format!(
                "The probe writes the board it is wired to; checked: {checked}"
            ));
            // The shared rule (confirm.rs): --probe with --yes answers it;
            // a terminal is asked (with any other reason, in one question).
            let q = format!("is probe {sel} wired to {name} ({})?", t.chip);
            if crate::confirm::decide(
                env,
                req.yes,
                req.probe.is_some(),
                "--probe VID:PID:SERIAL",
                &name,
                &q,
            )? == crate::confirm::Unchecked::Ask
            {
                confirm.push(q);
            }
        }
    }

    stop_if_interrupted(env, &name)?;
    if !confirm.is_empty() && !env.interactive() {
        return Err(Failure::refused(
            Message::error(format!("{name}: not confirmed and no terminal to ask"))
                .help(format!(
                    "run it on a terminal, or {}",
                    if unknown_state {
                        "with --accept-unknown-state"
                    } else {
                        "with --probe VID:PID:SERIAL --yes"
                    }
                ))
                .list("To confirm", confirm),
        ));
    }
    if check {
        for c in &confirm[..state_reasons] {
            env.notice(c);
        }
        return Ok(prechecked(&name));
    }
    if !confirm.is_empty() {
        env.gap();
        for c in &confirm {
            env.notice(c);
        }
        if !crate::confirm::go_ahead(env) {
            return Err(Failure::refused("not confirmed"));
        }
    } else if env.interactive() && !req.yes {
        env.gap();
        // Only a board that is running resets into its bootloader; the
        // unknown and probe-only cases printed their own warning above.
        if !crate::confirm::go_ahead(env) {
            return Err(Failure::refused("not confirmed"));
        }
    }

    // Write and reset.
    let copy = prebuilt
        .map(crate::private::PrivateCopy::new)
        .transpose()
        .map_err(|e| {
            Failure::refused(format!(
                "a private copy of the checked image for probe-rs: {e}\nnothing was written, {name} was not reset"
            ))
        })?;
    let dl = match &copy {
        Some(c) => probe::download_command(&p.target.probe_chip(), &sel, c.path()),
        None => p.download_command(&sel),
    };
    env.gap();
    env.line(&format!("running: {}", dl.render()));
    match env.run(&dl, p.timeouts.download) {
        Ok(Some(0)) if env.interrupted() => {
            return Err(Failure::failed(
                Message::error(format!(
                    "flash interrupted: the write was let finish, {name} was not reset"
                ))
                .detail(format!(
                    "{name} is probably halted with the new image, unchecked"
                ))
                .help("run the flash again (the probe can always rewrite it; the bootloader region is never written)"),
            ));
        }
        Ok(Some(0)) => {}
        r => {
            let what = match r {
                Ok(code) => format!(
                    "`probe-rs download` failed ({})",
                    code.map_or("killed".into(), |c| format!("exit {c}"))
                ),
                Err(e) => e,
            };
            return Err(Failure::failed(
                Message::error(format!(
                    "{}{what}",
                    if env.interrupted() {
                        "flash interrupted: "
                    } else {
                        ""
                    }
                ))
                .detail(format!(
                    "{name} is likely halted with a partly written image; it may not start"
                ))
                .help("fix the cause above and run this again (the probe can always rewrite it)"),
            ));
        }
    }
    if req.run {
        // `debug-run`: the image is written and verified above with `flash`'s
        // interrupt handling; `probe-rs run --preverify` reads it back,
        // skips the write, resets and streams the defmt log from the
        // start until the user stops it (env passes the interrupt on as
        // SIGINT). No come-back check.
        let elf = copy.as_ref().map_or(p.target.elf.as_path(), |c| c.path());
        let run = probe::run_command(
            &p.target.probe_chip(),
            &sel,
            elf,
            p.target.behind_bootloader(),
        );
        env.line(&format!("running: {}", run.render()));
        let r = env.run(&run, crate::RUN_TIMEOUT);
        drop(copy);
        if env.interrupted() {
            return Ok(format!(
                "Stopped: the image is written and verified; {name} may be left halted (power-cycle it, or run again)"
            ));
        }
        return match r {
            Ok(Some(0)) => Ok(format!("Done: {name} runs the new image")),
            r => Err(Failure::failed(
                Message::error(format!(
                    "`probe-rs run` ended ({}): the image is written and verified, but {name} may be halted",
                    match r {
                        Ok(code) => code.map_or("killed".into(), |c| format!("exit {c}")),
                        Err(e) => e,
                    }
                ))
                .help("run it again, or flash with `ks-fw flash` for the come-back check"),
            )),
        };
    }
    // The copy is not needed past the write: removed now, before the
    // reset and the come-back wait.
    drop(copy);
    let rs = p.reset_command(&sel);
    env.line(&format!("running: {}", rs.render()));
    match env.run(&rs, p.timeouts.short_tool) {
        Ok(Some(0)) => {}
        r => {
            let what = match r {
                Ok(code) => format!(
                    "`probe-rs reset` failed ({})",
                    code.map_or("killed".into(), |c| format!("exit {c}"))
                ),
                Err(e) => e,
            };
            return Err(Failure::failed(
                Message::error(what)
                    .detail("the image is written and verified, but the MCU may still be halted")
                    .help(format!(
                        "run `{}` or power-cycle the board, then `ks-device --serial <tty> identify`",
                        rs.render()
                    )),
            ));
        }
    }

    // 4.4: back under the new id, Identify, build hash.
    come_back(
        p,
        env,
        &name,
        &new_id,
        usb_before.as_deref(),
        answered_id.as_deref(),
    )
}

/// The come-back check found this run's build hash under the new id, but
/// on a schema other than this tool's (K-505): expected when a tool older
/// or newer than the firmware source flashes it (a deployed `ks-fw` with a
/// newer checkout). `None` when the schema matches or the build hash
/// differs (the general mismatch). Otherwise the image id decides
/// (K-475, user decision 2026-12-15), as it does not depend on the schema:
/// - the image has an id and the board reports it: the image written runs,
///   a success; `Ok` holds the notice that only the schema differs;
/// - the image has an id and the board reports another (or none): the
///   image-id failure ([`image_id_check`]);
/// - the image has no id: not a success, the message says what differs
///   (the build hash does not cover the code) instead of "another image".
pub(crate) fn schema_only_differs(
    p: &FlashPlan,
    name: &str,
    new_id: &str,
    ident: &kiseki_proto::Identity,
) -> Option<Result<String, Failure>> {
    let (build_hash, schema_hash) = (ident.build_hash, ident.schema_hash);
    if schema_hash == SCHEMA_HASH || build_hash != p.target.build_hash {
        return None;
    }
    if p.image_id.is_some() {
        return Some(image_id_mismatch(p, name, ident.image_id).map(|()| {
            format!(
                "{name} came back with the image id of the image written, on schema {schema_hash:#018x}, not this tool's {SCHEMA_HASH:#018x}: this tool is built from other (likely older) sources than the image"
            )
        }));
    }
    Some(Err(Failure::failed(
        Message::error(format!(
            "{name} came back as `{new_id}` with this run's build hash {build_hash:#018x}, but on schema {schema_hash:#018x}, not this tool's {SCHEMA_HASH:#018x}: the image was most likely written, but this tool cannot check it"
        ))
        .detail("a flash tool built from other sources than the image (an older deployed ks-fw with a newer checkout, or the other way round) gives this; the image has no image id to tell its code apart")
        .help("check the board with `ks-device identify` built from the same sources as the image; to flash with a check, use a tool built from those sources"),
    )))
}

/// The come-back's image check (K-475): a board that came back with the
/// right id, schema and build hash must also report the image id of the
/// image written ([`FlashPlan::image_id`]; not checked without one, which
/// a notice says). The
/// build hash covers board, link and options only, so this is what tells
/// the image written from other code built for the same board.
pub(crate) fn image_id_check(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    got: kiseki_proto::ImageId,
) -> Result<(), Failure> {
    if p.image_id.is_none() {
        env.notice(&format!(
            "{name}: the image has no image id (not built by `ks-fw build`, or from before the image id): the come-back check cannot compare image ids for it"
        ));
    }
    image_id_mismatch(p, name, got)
}

/// [`image_id_check`] without its notice: `Err` when the image has an id
/// and the board reports another one (or none).
fn image_id_mismatch(p: &FlashPlan, name: &str, got: kiseki_proto::ImageId) -> Result<(), Failure> {
    let Some(want) = p.image_id else {
        return Ok(());
    };
    if got == want {
        return Ok(());
    }
    Err(Failure::failed(
        Message::error(format!(
            "{name} came back with image id {got}, not {want}: it runs other firmware code than the image written"
        ))
        .detail("its build hash matches: the same board, link and options, other code (or firmware older than the image id)")
        .help(if enters_bootloader(p.method) {
            "the bootloader started an image other than the one written: run this again"
        } else {
            "the write did not take, or the probe is wired to another board: check the wiring and run this again"
        }),
    ))
}

/// The come-back check's verdict on the identity `ident` the board
/// answered with after the flash: the id `new_id`, this host's schema, this
/// run's build hash and the image id of the image written ([`image_id_check`];
/// a schema-only difference by [`schema_only_differs`]). `Ok` is the
/// success line.
pub(crate) fn came_back_as(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    new_id: &str,
    ident: &kiseki_proto::Identity,
) -> Result<String, Failure> {
    let got = ident.device_id.to_string();
    if got == new_id
        && let Some(r) = schema_only_differs(p, name, new_id, ident)
    {
        env.notice(&r?);
        return Ok(format!("Device is ready as '{new_id}'"));
    }
    if got != new_id || ident.schema_hash != SCHEMA_HASH || ident.build_hash != p.target.build_hash
    {
        return Err(Failure::failed(
            Message::error(format!(
                "{name} came back as `{got}` with build hash {:#018x}{}, not `{new_id}` with {:#018x}",
                ident.build_hash,
                if ident.schema_hash == SCHEMA_HASH {
                    String::new()
                } else {
                    format!(
                        " (schema {:#018x}, this host {SCHEMA_HASH:#018x})",
                        ident.schema_hash
                    )
                },
                p.target.build_hash,
            ))
            .detail(kiseki_board::build_word::explain(
                p.target.build_hash,
                "the image is for",
                Some(&p.target.board),
                ident.build_hash,
                "the board runs",
                &[],
            ))
            .help(if enters_bootloader(p.method) {
                "the bootloader started an image other than the one written: run this again"
            } else {
                "the write did not take, or the probe is wired to another board: check the wiring and run this again"
            }),
        ));
    }
    image_id_check(p, env, name, ident.image_id)?;
    Ok(format!("Device is ready as '{new_id}'"))
}

pub(crate) fn come_back(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    new_id: &str,
    usb_before: Option<&str>,
    old_id: Option<&str>,
) -> Result<String, Failure> {
    let clock = env.clock();
    let end = clock.now() + p.timeouts.come_back;
    let mut last = String::from("not on USB");
    let mut seen: Vec<String>;
    loop {
        let devs = env.usb_devices();
        seen = devs.iter().map(|(i, _)| i.clone()).collect();
        // A chip-suffixed image on another board of the kind: it appears on
        // this board's USB path under its own suffix (a board waiting in
        // Katapult shows no chip id before the write; ksk-mxnz finding 3).
        if let Some(b) = usb_before {
            for (i, path) in &devs {
                if let Some(other) = other_chip_suffix(&p.target, new_id, i)
                    && env.usb_path(path).as_deref() == Some(b)
                {
                    return Err(Failure::failed(wrong_board_flashed(
                        name, new_id, i, &other,
                    )));
                }
            }
        }
        if let Some((_, path)) = devs.iter().find(|(i, _)| i == new_id) {
            let here = env.usb_path(path);
            if let (Some(b), Some(h)) = (usb_before, here.as_deref())
                && b != h
            {
                return Err(Failure::failed(
                    Message::error(format!(
                        "a device `{new_id}` appeared on USB {h}, not on {b} where {name} was: another board with the same id?"
                    ))
                    .detail(format!("{name} is in an unknown state"))
                    .help(format!(
                        "unplug the other board and check {name} with `ks-device devices`"
                    )),
                ));
            }
            match try_identify(env, path) {
                Ok(ident) => return came_back_as(p, env, name, new_id, &ident),
                Err(e) => last = e,
            }
        }
        if clock.now() >= end {
            break;
        }
        if env.interrupted() {
            // Nothing is left to protect: the image is written and the
            // board was started; only the check is skipped.
            return Err(Failure::failed(
                Message::error(format!(
                    "interrupted while waiting for {name}: the image was written and the board started, but was not checked"
                ))
                .help("check it with `ks-device devices`"),
            ));
        }
        clock.sleep(p.timeouts.poll);
    }
    let mut old = old_id
        .filter(|o| *o != new_id && seen.iter().any(|s| s == o))
        .map(|o| format!("\nstill on USB under its old id `{o}`: the new image did not start, or the probe is wired to another board"))
        .unwrap_or_default();
    // Without this board's USB path the come-back cannot tell a board of
    // the same kind that was there before from the one just written.
    for i in &seen {
        if Some(i.as_str()) != old_id
            && let Some(other) = other_chip_suffix(&p.target, new_id, i)
        {
            old.push('\n');
            old.push_str(&maybe_wrong_board(new_id, i, &other));
        }
    }
    let (what, help) = match p.method {
        Method::Rp2040Rom => (
            "the image was written and read back through the RP2040 ROM, then the board rebooted",
            "check `ks-device devices`; to flash again, hold BOOT while plugging it in and run with --usb-path <its USB path>",
        ),
        Method::Katapult => (
            "the image was written and read back through Katapult, then started; the board may wait in Katapult again",
            "check `ks-device devices`; to flash again, reach Katapult by its double reset or button and run with --port <its node>",
        ),
        Method::ProbeRs => (
            "the image was written by the probe; the board is likely running something else or nothing",
            "check the probe wiring and `ks-device devices`, then run this again",
        ),
    };
    let mut m = Message::error(format!(
        "{name} did not come back as `{new_id}` within {} s ({last})",
        p.timeouts.come_back.as_secs(),
    ));
    m.details
        .extend(old.lines().filter(|l| !l.is_empty()).map(String::from));
    Err(Failure::failed(
        m.detail(what).help(help).list("Kiseki USB devices", seen),
    ))
}

/// For a chip-suffixed target coming back as `new_id`: the chip suffix of
/// `got` when it is the same prefix with another suffix (another board of
/// the kind running this image, or `-none`).
fn other_chip_suffix(t: &crate::Target, new_id: &str, got: &str) -> Option<String> {
    if !t.chip_suffix || got == new_id {
        return None;
    }
    let (prefix, _) = kiseki_proto::identity::split_chip_suffixed_id(new_id)?;
    let s = got.strip_prefix(prefix)?.strip_prefix('-')?;
    (s.len() == 4 && !s.contains('-')).then(|| s.to_string())
}

/// The come-back failure of a chip-suffixed image written to another
/// board of the kind. `sure`: it appeared on this board's USB path.
fn wrong_board_flashed(name: &str, new_id: &str, got: &str, suffix: &str) -> Message {
    let want = new_id.rsplit_once('-').map_or("", |(_, s)| s);
    Message::error(format!(
        "WRONG BOARD FLASHED: it came back as `{got}` (chip suffix {suffix}), not {name} `{new_id}` (chip suffix {want})"
    ))
    .detail(format!(
        "that board now runs {name}'s image; {name} itself was not flashed"
    ))
    .help(format!(
        "flash the board whose Katapult CAN UUID starts with {want}, or name `{got}` in the config (`id=\"{got}\"`)"
    ))
}

/// The line for a come-back failure when a board of the same kind appeared
/// that may be the wrong one.
fn maybe_wrong_board(new_id: &str, got: &str, suffix: &str) -> String {
    let want = new_id.rsplit_once('-').map_or("", |(_, s)| s);
    format!(
        "`{got}` is on USB: if it was not there before, the WRONG BOARD was flashed (chip suffix {suffix}, not {want})"
    )
}

/// The chip's unique ID read through probe `sel` at `addr`; `Err` says why
/// it could not be read.
fn read_probe_uid(
    p: &FlashPlan,
    env: &mut dyn Env,
    sel: &str,
    addr: u32,
) -> Result<[u8; 12], String> {
    let rd = probe::read_uid_command(&p.target.probe_chip(), sel, addr);
    env.line(&format!("running: {}", rd.render()));
    match env.capture(&rd, p.timeouts.short_tool) {
        Ok((Some(0), out)) => probe::parse_uid_words(&out)
            .ok_or_else(|| format!("`probe-rs read` gave no UID words: {}", out.trim())),
        Ok((code, _)) => Err(format!(
            "`probe-rs read` of the UID failed ({})",
            code.map_or("killed".into(), |c| format!("exit {c}"))
        )),
        Err(e) => Err(e),
    }
}

fn try_identify(
    env: &mut dyn Env,
    path: &Path,
) -> Result<kiseki_proto::identity::Identity, String> {
    let mut s = env.open(&path.display().to_string())?;
    s.identify()
}
