// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The flash sequence (proposal sections 4.1 to 4.4) for the probe-rs
//! method.

use crate::env::{BoardState, Env};
use crate::{Failure, Finding, FlashPlan, Method, probe};
use kiseki_link::owner::{self, Claim, OwnershipError};
use kiseki_proto::SCHEMA_HASH;
use std::path::{Path, PathBuf};

/// The identity locks of a run: the new id and the previous one.
pub(crate) fn identity_claims(p: &FlashPlan) -> Vec<Claim> {
    let mut v = Vec::new();
    // Not looked for on its link (`--run --dead-board` on a CAN or UART
    // link, or without an id): no claim names it (a CAN claim needs the
    // interface, which --run does not take).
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
        OwnershipError::InUse { owner, .. } => Failure::refused(format!(
            "device {name} is owned by {}. Stop it (systemctl stop kiseki-printer, or end that kiseki-printer or kiseki-device run) and run this again. Nothing was sent to the board.",
            holder(owner)
        )),
        e => Failure::refused(format!("device {name}: {e}")),
    }
}

/// What is known of the board before the flash.
pub(crate) enum Known {
    State(BoardState),
    Unknown(String),
}

pub(crate) const WARNING_TAIL: &str = "Its stepper drivers release at the reset: an unbraked Z axis DROPS. Support the gantry/bed now.";

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub(crate) fn motors(v: &[u8]) -> String {
    v.iter().map(u8::to_string).collect::<Vec<_>>().join(", ")
}

/// Run the plan. `Ok` is the success line, printed only after the device
/// answered under its new id with this run's build hash.
pub fn flash(p: &FlashPlan, env: &mut dyn Env) -> Result<String, Failure> {
    let name = p.name();
    let t = &p.target;
    let req = &p.request;
    // The image file is read once, here: what is checked below is what
    // every method writes (Katapult and the RP2040 ROM from these bytes,
    // probe-rs from a private copy of them), whatever happens to the file
    // afterwards. probe-rs with an image this run built reads the build
    // output itself.
    let elf = match (t.prebuilt, p.method) {
        (true, _) | (_, Method::Katapult | Method::Rp2040Rom) => {
            Some(env.read_image(&t.elf).map_err(|e| {
                Failure::refused(format!("cannot read the image: {e}. Nothing was touched"))
            })?)
        }
        _ => None,
    };
    let elf = elf.as_deref();
    // A prebuilt image: its build identity before anything is touched.
    if let Some(bytes) = elf.filter(|_| t.prebuilt) {
        crate::check_prebuilt(t, bytes)?;
    }
    // Katapult: the image is checked before anything is touched.
    let image = match (p.method, elf) {
        (Method::Katapult, Some(b)) => Some(crate::katflow::load_image(p, b)?),
        _ => None,
    };
    // RP2040: the flash pages (and the UF2 file) before anything is touched.
    let rp = match (p.method, elf) {
        (Method::Rp2040Rom, Some(b)) => Some(crate::rpflow::load(p, b)?),
        _ => None,
    };
    if let (Method::Katapult, crate::LinkClass::Can, Some(img)) = (p.method, t.link, &image) {
        return crate::canflow::flash(p, env, img);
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
            return crate::rpflow::uf2_dir(p, env, img, dir);
        }
        if let Some(u) = &req.usb_path {
            return crate::rpflow::already_in(p, env, img, u);
        }
    }

    // A board already in Katapult, named by --port (proposal 4.1 case 3).
    if let (Some(img), Finding::Port(port)) = (&image, &p.finding)
        && env.is_katapult(Path::new(port))
    {
        return crate::katflow::already_in(p, env, port, img);
    }

    // 4.1: find it.
    let path: Option<PathBuf> = match &p.finding {
        Finding::Can { .. } | Finding::KatapultUuid { .. } => {
            return Err(Failure::refused(format!(
                "{name}: a CAN device is flashed only by the katapult method"
            )));
        }
        Finding::Port(port) => Some(PathBuf::from(port)),
        Finding::ProbeOnly { why } => {
            env.say(&format!(
                "{name}: not looked for on its link ({why}); --dead-board: through the debug probe without asking it anything"
            ));
            None
        }
        Finding::ById { id, previous } => {
            let devs = env.usb_devices();
            if let Some((_, path)) = devs.iter().find(|(i, _)| i == id) {
                Some(path.clone())
            } else if let Some((prev, path)) = previous
                .as_ref()
                .and_then(|pr| devs.iter().find(|(i, _)| i == pr))
            {
                env.say(&format!(
                    "found {name} under its previous id {prev}; it will come back as {id}"
                ));
                Some(path.clone())
            } else if req.dead_board {
                env.say(&format!(
                    "{name} (id `{id}`) is not on USB; --dead-board: flashing by probe without asking it anything"
                ));
                None
            } else {
                let seen: Vec<&str> = devs.iter().map(|(i, _)| i.as_str()).collect();
                if p.method == Method::Rp2040Rom {
                    return Err(Failure::refused(format!(
                        "{name}: no Kiseki USB device with id `{id}` (found: {}). Nothing was touched. \
                         An RP2040 in its ROM bootloader (BOOT held at plug-in, a blank board) is written only when named: --usb-path <its USB port path>",
                        if seen.is_empty() {
                            "none".into()
                        } else {
                            seen.join(", ")
                        }
                    )));
                }
                return Err(Failure::refused(format!(
                    "{name}: no Kiseki USB device with id `{id}`{} (found: {}). Nothing was touched. \
                     If the board runs no Kiseki image (blank, crashed, another firmware) and the debug probe is wired to it, \
                     --dead-board flashes it without the state and identity checks (both unknown: a terminal confirmation, or --accept-unknown-state with --probe --yes)",
                    previous
                        .as_ref()
                        .map(|pr| format!(" or previous id `{pr}`"))
                        .unwrap_or_default(),
                    if seen.is_empty() {
                        "none".into()
                    } else {
                        seen.join(", ")
                    }
                )));
            }
        }
    };

    // 4.3: Identify and the state, then close the port.
    let mut usb_before: Option<String> = None;
    let mut answered_id: Option<String> = None;
    let mut schema_ok = false;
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
                    return Err(Failure::refused(format!(
                        "device {name} is owned by another process: {e}. Stop it and run this again."
                    )));
                }
                Err(e) if req.dead_board => {
                    Known::Unknown(format!("{shown} cannot be opened ({e})"))
                }
                Err(e) => {
                    return Err(Failure::refused(format!(
                        "{name}: {e}. Nothing was touched (--dead-board to flash a board that does not answer)"
                    )));
                }
                Ok(mut s) => match s.identify() {
                    Err(e) if req.dead_board => {
                        Known::Unknown(format!("{shown} does not answer Identify ({e})"))
                    }
                    Err(e) => {
                        return Err(Failure::refused(format!(
                            "{name} on {shown} does not answer Identify ({e}). Nothing else was sent. \
                             If it runs no Kiseki image and the probe is wired to it: --dead-board"
                        )));
                    }
                    Ok(ident) => {
                        let got = ident.device_id.to_string();
                        if let Some(id) = &t.id
                            && got != *id
                            && t.previous_id.as_deref() != Some(got.as_str())
                        {
                            return Err(Failure::refused(format!(
                                "the device on {shown} is `{got}`, not {name} (`{id}`{}). Nothing else was sent; nothing was flashed",
                                t.previous_id
                                    .as_ref()
                                    .map(|pr| format!(" or its previous id `{pr}`"))
                                    .unwrap_or_default()
                            )));
                        }
                        env.say(&format!(
                            "{name}: `{got}` on {shown}{}, build hash {:#018x}",
                            usb_before
                                .as_ref()
                                .map(|u| format!(" (USB {u})"))
                                .unwrap_or_default(),
                            ident.build_hash
                        ));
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
        // --run has no come-back check: nothing waits for an id.
        None if req.run => "<no id: not checked>".into(),
        None => {
            return Err(Failure::refused(format!(
                "{name}: the image has no device id and the board did not answer: there would be nothing to check after the flash. Nothing was touched"
            )));
        }
    };

    let (confirm, unknown_state) = check_known(p, env, &name, &known)?;

    let pre = Pre {
        name,
        path,
        usb_before,
        answered_id,
        new_id,
        known,
        confirm,
        unknown_state,
        schema_ok,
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
    let warning = format!("WARNING: flashing resets {name}. {WARNING_TAIL}");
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
                return Err(Failure::refused(format!(
                    "{name} is moving (motor {} has a stream running or queued): a moving board is never reset, whatever the flags. \
                     Let it finish or stop it, then run this again. Nothing was touched",
                    motors(&st.moving)
                )));
            }
            if !st.heaters_on.is_empty() && (!enters_bootloader(p.method) || !req.force_release) {
                let hs: Vec<String> = st
                    .heaters_on
                    .iter()
                    .map(|(h, d)| {
                        if *d == 0 {
                            format!("heater {h} is armed (a target is set; duty 0 % right now)")
                        } else {
                            format!(
                                "heater {h} is on (duty {:.0} %)",
                                f64::from(*d) * 100.0 / 65535.0
                            )
                        }
                    })
                    .collect();
                let why = if enters_bootloader(p.method) {
                    "The bootloader entry cuts it (heaters off before the reset); run again with --force-release to accept that, or"
                } else {
                    "The probe halts the MCU with its outputs frozen, so a heater would stay on while the image is written."
                };
                return Err(Failure::refused(format!(
                    "{name}: {}. {why} \
                     Turn it off from the host that set it (M104 S0 / M140 S0, or stop that host: the heater's own deadline then cuts it \
                     within seconds) and run this again; this tool only reads the board, so retrying never keeps a heater on. Nothing was touched",
                    hs.join(", ")
                )));
            }
            if !st.heaters_on.is_empty() {
                env.say(&format!(
                    "{name}: a heater is on; --force-release: the bootloader entry cuts it before the reset"
                ));
            }
            if !st.enabled.is_empty() {
                let what = format!(
                    "motor {} is enabled and holding; resetting releases it",
                    motors(&st.enabled)
                );
                if !req.force_release {
                    return Err(Failure::refused(format!(
                        "{name}: {what} (an unbraked Z drops). Release the drivers first (they also release by themselves at the board's \
                         host-loss timeout once no host talks to it; this tool's reads do not count), or support the axis and run again \
                         with --force-release. Nothing was touched"
                    )));
                }
                env.say(&format!("{name}: {what}"));
                env.say(&warning);
            }
        }
        Known::Unknown(why) => {
            unknown_state = true;
            env.say(&format!("{name}: state unknown: {why}"));
            env.say(&format!(
                "WARNING: flashing resets {name}. Its stepper drivers release at the reset: an unbraked Z axis DROPS; support it now. \
                 Whether a heater is on is NOT known: {}",
                if enters_bootloader(p.method) {
                    "if one is, the bootloader entry (or the reset) cuts it."
                } else {
                    "if one is, it stays on, frozen, while the probe writes (the MCU is halted) and is cut at the reset."
                }
            ));
            if req.accept_unknown_state {
                env.say("--accept-unknown-state: continuing with the state unknown");
            } else if !env.interactive() {
                // Refused before the probe is touched at all. With the
                // state unknown the UID was not read either, so the
                // probe's identity cannot be checked: name every flag the
                // run needs, not one per refusal.
                let identity = if p.method == Method::ProbeRs && !(req.yes && req.probe.is_some()) {
                    " and, since the board's identity cannot be checked through the probe either, \
                     --probe VID:PID:SERIAL --yes"
                } else {
                    ""
                };
                return Err(Failure::refused(format!(
                    "{name}: its state is unknown ({why}) and there is no terminal to ask: refused \
                     (--force-release and --yes do not accept an unknown state). Run it interactively, or, \
                     after supporting the axes, with --accept-unknown-state{identity}. Nothing was touched"
                )));
            } else {
                confirm.push(format!(
                    "the state of {name} is unknown ({why}): a heater may be on, drivers release (answered only here or by --accept-unknown-state)"
                ));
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
    pub(crate) new_id: String,
    pub(crate) known: Known,
    pub(crate) confirm: Vec<String>,
    pub(crate) unknown_state: bool,
    pub(crate) schema_ok: bool,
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
        ..
    } = pre;
    let t = &p.target;
    let req = &p.request;
    // 2.1: exactly one probe (or the one named); chip from the board file.
    let probes = match env.capture(&probe::list_command(), p.timeouts.short_tool) {
        Ok((Some(0), out)) => probe::parse_list(&out),
        Ok((code, _)) => {
            return Err(Failure::refused(format!(
                "`probe-rs list` failed ({}); nothing was touched",
                code.map_or("killed".into(), |c| format!("exit {c}"))
            )));
        }
        Err(e) => {
            return Err(Failure::refused(format!(
                "{e}. Is probe-rs installed and on PATH (fw/README.md)? Nothing was touched"
            )));
        }
    };
    let list = |v: &[&probe::ProbeEntry]| {
        v.iter()
            .map(|e| format!("  {}", e.line))
            .collect::<Vec<_>>()
            .join("\n")
    };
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
                "no debug probe found (`probe-rs list`); connect the probe to the board's SWD header. Nothing was touched",
            ));
        }
        ([], Some(sel)) => {
            return Err(Failure::refused(format!(
                "no debug probe matches --probe {sel}; probes:\n{}\nNothing was touched",
                list(&all)
            )));
        }
        (_, sel) => {
            return Err(Failure::refused(format!(
                "{} debug probes {}; a probe says nothing about which board it is wired to, so the tool will not guess:\n{}\n\
                 Name the one wired to {name} with --probe VID:PID:SERIAL. Nothing was touched",
                chosen.len(),
                sel.as_ref()
                    .map_or("are attached".into(), |s| format!("match --probe {s}")),
                list(&chosen)
            )));
        }
    };
    // Every later call names this probe in full.
    let Some(sel) = entry.selector.clone() else {
        return Err(Failure::refused(format!(
            "cannot tell the VID:PID of the probe `probe-rs list` shows ({}), so the later calls could not name it. Nothing was touched",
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
                env.say(&format!(
                    "chip suffix: the chip behind the probe gives `{new_id}` (UID read through the probe)"
                ));
            }
            Err(e) => env.say(&format!(
                "CHIP SUFFIX NOT CHECKED ({e}): if the probe is wired to another board of this kind, it comes back under \
                 another id and the run fails after the write"
            )),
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
                    return Err(Failure::refused(format!(
                        "the debug probe {sel} is NOT wired to {name}: the chip behind it has UID {} (hash {got:#018x}, \
                         default id `{}`), {name} reported UID hash {want:#018x} over its link. Wire the probe to {name}'s SWD \
                         header or name the right probe with --probe. Nothing was written",
                        hex(&uid),
                        kiseki_proto::identity::derive_device_id(&uid)
                    )));
                }
                Ok(got)
            }
            Err(e) => Err(e),
        },
    };

    env.say(&format!(
        "about to write and reset through debug probe {sel} ({}), chip {}",
        entry.line, t.chip
    ));
    env.say(&format!("board checked: {checked}"));
    match &identity {
        Ok(h) => env.say(&format!(
            "identity: the chip behind the probe has the unique ID {name} reported (hash {h:#018x}): same board"
        )),
        Err(why) => {
            env.say(&format!(
                "IDENTITY NOT CHECKED ({why}): the probe writes and resets the board it is WIRED to, whichever that is; \
                 only {checked} was checked"
            ));
            // The shared rule (confirm.rs): --probe with --yes answers it;
            // a terminal is asked (with any other reason, in one question).
            let q = format!(
                "the identity is not checked: is probe {sel} ({}) wired to {name} ({})?",
                t.chip, entry.line
            );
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

    if !confirm.is_empty() {
        if !env.interactive() {
            return Err(Failure::refused(format!(
                "{name}: not confirmed and there is no terminal to ask:\n  {}\n{}Nothing was touched",
                confirm.join("\n  "),
                if unknown_state {
                    "Run it interactively, or (after supporting the axes) with --accept-unknown-state. "
                } else {
                    "Run it interactively, or with --probe VID:PID:SERIAL --yes. "
                }
            )));
        }
        for c in &confirm {
            env.say(&format!("  - {c}"));
        }
        if !env.ask(&format!(
            "Flash {name} through probe {sel} ({}) now (it resets)?",
            t.chip
        )) {
            return Err(Failure::refused("not confirmed; nothing was touched"));
        }
    } else if env.interactive()
        && !req.yes
        && !env.ask(&format!(
            "Flash {name} through probe {sel} ({}) now (it resets)?",
            t.chip
        ))
    {
        return Err(Failure::refused("not confirmed; nothing was touched"));
    }

    // Write and reset.
    let copy = prebuilt
        .map(crate::private::PrivateCopy::new)
        .transpose()
        .map_err(|e| {
            Failure::refused(format!(
                "a private copy of the checked image for probe-rs: {e}. Nothing was written and {name} was not reset"
            ))
        })?;
    let dl = match &copy {
        Some(c) => probe::download_command(&p.target.chip, &sel, c.path()),
        None => p.download_command(&sel),
    };
    env.say(&format!("running: {}", dl.render()));
    match env.run(&dl, p.timeouts.download) {
        Ok(Some(0)) if env.interrupted() => {
            return Err(Failure::failed(format!(
                "flash interrupted: `probe-rs download` was let finish (a cut-off write leaves a partial image) and {name} was NOT reset. \
                 Its state is unknown: probably halted with the new image written, not checked. This method never writes the bootloader region. \
                 To recover, run the flash again (or power-cycle the board and check it with `kiseki-device --serial <tty> identify`)"
            )));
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
            return Err(Failure::failed(format!(
                "{}{what}. {name} is likely halted with a partly written image (or its old one if the write never started); it may not start. \
                 The probe can always rewrite it (this method never writes the bootloader region): fix the cause shown above and run this again",
                if env.interrupted() {
                    "flash interrupted (the board's state is unknown, possibly a partial image): "
                } else {
                    ""
                }
            )));
        }
    }
    if req.run {
        // --run: the image is written and verified above with --flash's
        // interrupt handling; `probe-rs run --preverify` reads it back,
        // skips the write, resets and streams the defmt log from the
        // start until the user stops it (env passes the interrupt on as
        // SIGINT). No come-back check.
        let elf = copy.as_ref().map_or(p.target.elf.as_path(), |c| c.path());
        let run = probe::run_command(&p.target.chip, &sel, elf);
        env.say(&format!("running: {}", run.render()));
        let r = env.run(&run, crate::RUN_TIMEOUT);
        drop(copy);
        if env.interrupted() {
            return Ok(format!(
                "stopped (interrupt): `probe-rs run` ended; {name} runs the new image (written and verified before the run). \
                 If the stop came before probe-rs had started it, it may be left halted: power-cycle it or run again"
            ));
        }
        return match r {
            Ok(Some(0)) => Ok(format!("`probe-rs run` ended; {name} runs the new image")),
            r => Err(Failure::failed(format!(
                "`probe-rs run` ended ({}): the new image is written and verified, but {name} may be halted; \
                 run it again, or flash with --flash for the come-back check",
                match r {
                    Ok(code) => code.map_or("killed".into(), |c| format!("exit {c}")),
                    Err(e) => e,
                }
            ))),
        };
    }
    // The copy is not needed past the write: removed now, before the
    // reset and the come-back wait.
    drop(copy);
    let rs = p.reset_command(&sel);
    env.say(&format!("running: {}", rs.render()));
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
            return Err(Failure::failed(format!(
                "{what}. The new image is written and verified by probe-rs but may not be running (the MCU may still be halted). \
                 Run `{}` or power-cycle the board, then check it with `kiseki-device --serial <tty> identify`",
                rs.render()
            )));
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
                        name, new_id, i, &other, true,
                    )));
                }
            }
        }
        if let Some((_, path)) = devs.iter().find(|(i, _)| i == new_id) {
            let here = env.usb_path(path);
            if let (Some(b), Some(h)) = (usb_before, here.as_deref())
                && b != h
            {
                return Err(Failure::failed(format!(
                    "a device `{new_id}` appeared on USB path {h}, not on {b} where {name} was: another board with the same id? \
                     {name} is in an unknown state; unplug the other board and check {name} with `kiseki-device devices`"
                )));
            }
            match try_identify(env, path) {
                Ok(ident) => {
                    let got = ident.device_id.to_string();
                    if got != new_id
                        || ident.schema_hash != SCHEMA_HASH
                        || ident.build_hash != p.target.build_hash
                    {
                        return Err(Failure::failed(format!(
                            "{name} came back as `{got}` with build hash {:#018x} (schema {:#018x}), not `{new_id}` with {:#018x}: \
                             the image now running is not the one this run built ({}). Run this again",
                            ident.build_hash,
                            ident.schema_hash,
                            p.target.build_hash,
                            if enters_bootloader(p.method) {
                                "the bootloader started an image other than the one written"
                            } else {
                                "the write did not take, or the probe is wired to another board: check the probe wiring"
                            }
                        )));
                    }
                    return Ok(format!(
                        "flashed {name}: {} build hash {:#018x}, came back as {new_id}",
                        p.target.elf.display(),
                        p.target.build_hash
                    ));
                }
                Err(e) => last = e,
            }
        }
        if clock.now() >= end {
            break;
        }
        if env.interrupted() {
            // Nothing is left to protect: the image is written and the
            // board was started; only the check is skipped.
            return Err(Failure::failed(format!(
                "interrupted while waiting for {name} to come back: the image was written and the board started; \
                 it was NOT checked that the new image runs. Check with `kiseki-device devices`"
            )));
        }
        clock.sleep(p.timeouts.poll);
    }
    let mut old = old_id
        .filter(|o| *o != new_id && seen.iter().any(|s| s == o))
        .map(|o| format!(" It is still on USB under its old id `{o}`: the new image did not start, or the probe is wired to another board."))
        .unwrap_or_default();
    // Without this board's USB path the come-back cannot tell a board of
    // the same kind that was there before from the one just written.
    for i in &seen {
        if Some(i.as_str()) != old_id
            && let Some(other) = other_chip_suffix(&p.target, new_id, i)
        {
            old.push(' ');
            old.push_str(&wrong_board_flashed(name, new_id, i, &other, false));
        }
    }
    if p.method == Method::Rp2040Rom {
        return Err(Failure::failed(format!(
            "{name} did not come back under id `{new_id}` within {} s ({last}; Kiseki USB devices seen: {}).{old} \
             The image was written through the RP2040 ROM (verified by read-back over PICOBOOT; not over a UF2 drive), then the board rebooted; it may not start (then the ROM \
             bootloader may appear again on its own). Check `kiseki-device devices`; to flash again, hold BOOT while plugging it in \
             and run with --usb-path <its USB path>",
            p.timeouts.come_back.as_secs(),
            if seen.is_empty() {
                "none".into()
            } else {
                seen.join(", ")
            }
        )));
    }
    if p.method == Method::Katapult {
        return Err(Failure::failed(format!(
            "{name} did not come back under id `{new_id}` within {} s ({last}; Kiseki USB devices seen: {}).{old} \
             The image was written and read back through Katapult, then started; it may not start, or the board waits in Katapult again. \
             Check `kiseki-device devices`; to flash again, reach Katapult by its double reset or button and run with --port <its node>",
            p.timeouts.come_back.as_secs(),
            if seen.is_empty() {
                "none".into()
            } else {
                seen.join(", ")
            }
        )));
    }
    Err(Failure::failed(format!(
        "{name} did not come back under id `{new_id}` within {} s ({last}; Kiseki USB devices seen: {}).{old} \
         The image was written by the probe; the board is likely running something else or nothing. \
         Check the probe wiring and `kiseki-device devices`, then run this again (the probe can always rewrite it)",
        p.timeouts.come_back.as_secs(),
        if seen.is_empty() {
            "none".into()
        } else {
            seen.join(", ")
        }
    )))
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
fn wrong_board_flashed(name: &str, new_id: &str, got: &str, suffix: &str, sure: bool) -> String {
    let want = new_id.rsplit_once('-').map_or("", |(_, s)| s);
    if sure {
        format!(
            "WRONG BOARD FLASHED: the board just written came back as `{got}` (chip suffix {suffix}), not {name} `{new_id}` \
             (chip suffix {want}). Its chip suffix could not be checked before the write (it showed no chip id). That board now \
             runs {name}'s image; {name} itself was not flashed. Flash the board whose Katapult CAN UUID starts with {want}, \
             or, if `{got}` is the board you mean, name it `id=\"{got}\"` in the config"
        )
    } else {
        format!(
            "`{got}` is on USB: if it was not there before this run, the WRONG BOARD was flashed (chip suffix {suffix}, \
             not {want}) and {name} itself was not."
        )
    }
}

/// The chip's unique ID read through probe `sel` at `addr`; `Err` says why
/// it could not be read.
fn read_probe_uid(
    p: &FlashPlan,
    env: &mut dyn Env,
    sel: &str,
    addr: u32,
) -> Result<[u8; 12], String> {
    let rd = probe::read_uid_command(&p.target.chip, sel, addr);
    env.say(&format!("running: {}", rd.render()));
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
