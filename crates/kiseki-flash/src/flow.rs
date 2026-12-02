// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The flash sequence (proposal sections 4.1 to 4.4) for the probe-rs
//! method.

use crate::env::{BoardState, Env};
use crate::{Failure, Finding, FlashPlan, probe};
use kiseki_link::owner::{self, Claim, OwnershipError};
use kiseki_proto::SCHEMA_HASH;
use std::path::{Path, PathBuf};

/// The identity locks of a run: the new id and the previous one.
pub(crate) fn identity_claims(p: &FlashPlan) -> Vec<Claim> {
    let mut v = Vec::new();
    for id in [&p.target.id, &p.target.previous_id].into_iter().flatten() {
        let c = Claim::UsbId(id.clone());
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

fn owned(name: &str, e: &OwnershipError) -> Failure {
    match e {
        OwnershipError::InUse { owner, .. } => Failure::refused(format!(
            "device {name} is owned by {}. Stop it (systemctl stop kiseki-daemon, or end that kiseki-cli session) and run this again. Nothing was sent to the board.",
            holder(owner)
        )),
        e => Failure::refused(format!("device {name}: {e}")),
    }
}

/// What is known of the board before the flash.
enum Known {
    State(BoardState),
    Unknown(String),
}

const WARNING_TAIL: &str = "Its stepper drivers release at the reset: an unbraked Z axis DROPS. Support the gantry/bed now. \
A heater that is on stays on while the probe writes (the MCU is halted with its outputs frozen) and is cut at the reset.";

fn motors(v: &[u8]) -> String {
    v.iter().map(u8::to_string).collect::<Vec<_>>().join(", ")
}

/// Run the plan. `Ok` is the success line, printed only after the device
/// answered under its new id with this run's build hash.
pub fn flash(p: &FlashPlan, env: &mut dyn Env) -> Result<String, Failure> {
    let name = p.name();
    let t = &p.target;
    let req = &p.request;
    if let Some(sel) = &req.probe
        && !probe::valid_selector(sel)
    {
        return Err(Failure::refused(format!(
            "--probe {sel}: expected VID:PID or VID:PID:SERIAL (hex ids, as `probe-rs list` shows them)"
        )));
    }

    // 4.2: the identity locks, old and new id, for the whole run.
    let _locks = owner::claim_all(&identity_claims(p)).map_err(|e| owned(&name, &e))?;

    // 4.1: find it.
    let path: Option<PathBuf> = match &p.finding {
        Finding::Port(port) => Some(PathBuf::from(port)),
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
                return Err(Failure::refused(format!(
                    "{name}: no Kiseki USB device with id `{id}`{} (found: {}). Nothing was touched. \
                     If the board runs no Kiseki image (blank, crashed, another firmware) and the debug probe is wired to it, \
                     --dead-board flashes it without the state check (its state is then unknown: --force-release or a prompt)",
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
    let known = match &path {
        None => Known::Unknown("the board was not found on its link".into()),
        Some(path) => {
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
                        if ident.schema_hash == SCHEMA_HASH {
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
        None => {
            return Err(Failure::refused(format!(
                "{name}: the image has no device id and the board did not answer: there would be nothing to check after the flash. Nothing was touched"
            )));
        }
    };

    let warning = format!("WARNING: flashing resets {name}. {WARNING_TAIL}");
    let mut asked = false;
    match &known {
        Known::State(st) => {
            if !st.moving.is_empty() {
                return Err(Failure::refused(format!(
                    "{name} is moving (motor {} has a stream running or queued): a moving board is never reset, whatever the flags. \
                     Let it finish or stop it, then run this again. Nothing was touched",
                    motors(&st.moving)
                )));
            }
            if !st.heaters_on.is_empty() {
                let hs: Vec<String> = st
                    .heaters_on
                    .iter()
                    .map(|(h, d)| {
                        format!(
                            "heater {h} is on (duty {:.0} %)",
                            f64::from(*d) * 100.0 / 65535.0
                        )
                    })
                    .collect();
                return Err(Failure::refused(format!(
                    "{name}: {}. The probe halts the MCU with its outputs frozen, so a heater would stay on while the image is written; \
                     turn it off (or let the host-loss timeout cut it) and run this again. Nothing was touched",
                    hs.join(", ")
                )));
            }
            if !st.enabled.is_empty() {
                let what = format!(
                    "motor {} is enabled and holding; resetting releases it",
                    motors(&st.enabled)
                );
                if !req.force_release {
                    return Err(Failure::refused(format!(
                        "{name}: {what} (an unbraked Z drops). Release the drivers first, or support the axis and run again with --force-release. Nothing was touched"
                    )));
                }
                env.say(&format!("{name}: {what}"));
                env.say(&warning);
            }
        }
        Known::Unknown(why) => {
            env.say(&format!("{name}: state unknown: {why}"));
            env.say(&warning);
            if req.force_release {
                env.say("--force-release: continuing");
            } else if env.interactive() {
                asked = true;
                if !env.ask(&format!("Continue and flash {name}?")) {
                    return Err(Failure::refused("not confirmed; nothing was touched"));
                }
            } else {
                return Err(Failure::refused(format!(
                    "{name}: its state is unknown ({why}) and there is no terminal to ask: refused. \
                     Run it interactively, or with --force-release after supporting the axes. Nothing was touched"
                )));
            }
        }
    }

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
    match (chosen.len(), &req.probe) {
        (1, _) => {}
        (0, None) => {
            return Err(Failure::refused(
                "no debug probe found (`probe-rs list`); connect the probe to the board's SWD header. Nothing was touched",
            ));
        }
        (0, Some(sel)) => {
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
    }

    if env.interactive()
        && !req.yes
        && !asked
        && !env.ask(&format!("Flash {name} now (it resets)?"))
    {
        return Err(Failure::refused("not confirmed; nothing was touched"));
    }

    // Write and reset.
    let dl = p.download_command();
    env.say(&format!("running: {}", dl.render()));
    match env.run(&dl, p.timeouts.download) {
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
                "{what}. {name} is likely halted with a partly written image (or its old one if the write never started); it may not start. \
                 The probe can always rewrite it: fix the cause shown above and run this again"
            )));
        }
    }
    let rs = p.reset_command();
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
                 Run `{}` or power-cycle the board, then check it with `kiseki-cli --port <tty> identify`",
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

fn come_back(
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
        if let Some((_, path)) = devs.iter().find(|(i, _)| i == new_id) {
            let here = env.usb_path(path);
            if let (Some(b), Some(h)) = (usb_before, here.as_deref())
                && b != h
            {
                return Err(Failure::failed(format!(
                    "a device `{new_id}` appeared on USB path {h}, not on {b} where {name} was: another board with the same id? \
                     {name} is in an unknown state; unplug the other board and check {name} with `kiseki-cli devices`"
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
                             the image now running is not the one this run built (the write did not take, or the probe is wired to another board). \
                             Check the probe wiring and run this again",
                            ident.build_hash, ident.schema_hash, p.target.build_hash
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
        clock.sleep(p.timeouts.poll);
    }
    let old = old_id
        .filter(|o| *o != new_id && seen.iter().any(|s| s == o))
        .map(|o| format!(" It is still on USB under its old id `{o}`: the new image did not start, or the probe is wired to another board."))
        .unwrap_or_default();
    Err(Failure::failed(format!(
        "{name} did not come back under id `{new_id}` within {} s ({last}; Kiseki USB devices seen: {}).{old} \
         The image was written by the probe; the board is likely running something else or nothing. \
         Check the probe wiring and `kiseki-cli devices`, then run this again (the probe can always rewrite it)",
        p.timeouts.come_back.as_secs(),
        if seen.is_empty() {
            "none".into()
        } else {
            seen.join(", ")
        }
    )))
}

fn try_identify(
    env: &mut dyn Env,
    path: &Path,
) -> Result<kiseki_proto::identity::Identity, String> {
    let mut s = env.open(&path.display().to_string())?;
    s.identify()
}
