// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Every device of a printer config in one run (`ks-fw flash` without
//! `--device`, K-735): every device pre-checked ([`crate::precheck`])
//! before the first is written, then each flashed in turn
//! ([`crate::flash`], its own confirmation and every refusal included),
//! CAN devices first and the board providing their CAN interface last,
//! stopping at the first failure. The whole printer's firmware backup
//! ([`backup_every`]) and restore ([`restore_every`]) run the same way.

use crate::{Env, ExitKind, Failure, FlashPlan, LinkClass};
use kiseki_term::Message;

/// The flags of `flash` that are for one board: refused by `ks-fw flash`
/// without `--device` (the user's decision on K-735, 2026-12-14). A
/// pre-check refusal whose help names one says to flash that device alone.
pub const ONE_BOARD_FLAGS: &[&str] = &[
    "--port",
    "--probe",
    "--usb-path",
    "--uf2-dir",
    "--katapult-uuid",
    "--dead-board",
    "--force-firmware-change",
    "--allow-link-change",
    "--flash-method",
];

/// The order the devices are written in, as indexes into `plans`: the CAN
/// devices first (finding one is a discovery bring-up, which resets the
/// node ids of every Kiseki device on the interface, and the interface may
/// be a USB board of the same config), then the others, then the boards
/// that provide a CAN interface ([`crate::Target::bridge`]: entering their
/// bootloader removes the interface the CAN devices are reached through);
/// each group in the order given. Backup and restore go in the same order.
pub fn flash_order(plans: &[FlashPlan]) -> Vec<usize> {
    let can = |i: &usize| plans[*i].target.link == LinkClass::Can;
    let bridge = |i: &usize| !can(i) && plans[*i].target.bridge.is_some();
    let first = (0..plans.len()).filter(can);
    let rest = (0..plans.len()).filter(|i| !can(i) && !bridge(i));
    let last = (0..plans.len()).filter(bridge);
    first.chain(rest).chain(last).collect()
}

/// Pre-check every plan, then flash each in [`flash_order`]. `Ok` is one
/// success line per device, in that order. A failure says which devices
/// were written and which were not.
pub fn flash_every(plans: &[FlashPlan], env: &mut dyn Env) -> Result<Vec<String>, Failure> {
    sequence(plans, env, crate::precheck, crate::flash, &FLASH)
}

pub(crate) type Step = fn(&FlashPlan, &mut dyn Env) -> Result<String, Failure>;

/// The words of a run of every device.
pub(crate) struct Words {
    /// What a device that went through is (`written`).
    done: &'static str,
    /// The line before each device (`Flashing`).
    doing: &'static str,
}

pub(crate) const FLASH: Words = Words {
    done: "written",
    doing: "Flashing",
};
const BACKUP: Words = Words {
    done: "read",
    doing: "Backing up",
};
const RESTORE: Words = Words {
    done: "written",
    doing: "Restoring",
};

/// [`flash_every`] with its two steps given (tests, backup, restore).
pub(crate) fn sequence(
    plans: &[FlashPlan],
    env: &mut dyn Env,
    check: Step,
    write: Step,
    w: &Words,
) -> Result<Vec<String>, Failure> {
    let order = flash_order(plans);
    let n = order.len();
    let names: Vec<String> = order.iter().map(|&i| plans[i].name()).collect();
    env.gap();
    env.line(&format!(
        "Checking {n} devices before any is {}: {}",
        w.done,
        names.join(", ")
    ));
    for &i in &order {
        if let Err(f) = check(&plans[i], env) {
            return Err(before_any(alone(f, &plans[i].name()), &names, w));
        }
    }
    let mut done = Vec::new();
    for (k, &i) in order.iter().enumerate() {
        // Before every write, the first included: a signal counted while a
        // tool ran (a pre-check's probe read, the last write) stops the
        // run before the next board is touched (K-735 review finding 1).
        if env.interrupted() {
            let f = Failure::refused(format!("interrupted: {} was not started", names[k]));
            return Err(if k == 0 {
                before_any(f, &names, w)
            } else {
                stopped(f, &names[k], &names[..k], &names[k..], w)
            });
        }
        env.gap();
        env.line(&format!("{} {} ({} of {n})", w.doing, names[k], k + 1));
        match write(&plans[i], env) {
            Ok(line) => {
                env.line(&line);
                done.push(line);
            }
            Err(mut f) => {
                // A restore that failed on the board: its recovery names a
                // flag for one board, which needs `--device` and the file.
                if let Some(spec) = &plans[i].request.restore
                    && f.kind != ExitKind::Refused
                {
                    f.message = Box::new((*f.message).detail(format!(
                        "to restore {} alone (--port and --katapult-uuid are for one board): ks-fw restore \
                         --config ... --device {} {}",
                        names[k],
                        plans[i].target.device.as_deref().unwrap_or(&names[k]),
                        spec.bin.display()
                    )));
                }
                return Err(stopped(f, &names[k], &names[..k], &names[k + 1..], w));
            }
        }
    }
    Ok(done)
}

/// A pre-check refusal of device `name` whose help names a flag for one
/// board (refused in this mode) says that flag needs `--device NAME`, so
/// following the help means flashing that device alone. A flag named only
/// in the text or details gets a help line of its own.
pub(crate) fn alone(mut f: Failure, name: &str) -> Failure {
    let named = |t: &str| -> Vec<&str> {
        ONE_BOARD_FLAGS
            .iter()
            .copied()
            .filter(|fl| t.contains(fl))
            .collect()
    };
    let only = |fl: &[&str]| format!("{} only with --device {name}", fl.join(", "));
    let m = &mut *f.message;
    let mut rewritten = false;
    for h in &mut m.help {
        let fl = named(h);
        if !fl.is_empty() {
            *h = format!("{h} ({})", only(&fl));
            rewritten = true;
        }
    }
    if !rewritten {
        let mut fl = named(&m.text);
        for d in &m.details {
            fl.extend(named(d));
        }
        fl.sort_unstable();
        fl.dedup();
        if !fl.is_empty() {
            m.help.push(format!("flash {name} alone: {}", only(&fl)));
        }
    }
    f
}

/// A pre-check failed: no device was written (or read).
fn before_any(mut f: Failure, names: &[String], w: &Words) -> Failure {
    f.message = Box::new((*f.message).detail(format!("not {}: {}", w.done, names.join(", "))));
    if f.kind == ExitKind::Refused {
        f.nothing = Some(if w.done == "read" {
            "No device was read."
        } else {
            "No device was written."
        });
    }
    f
}

/// Device `name` failed (or the run was interrupted before it) after
/// `written` were written; `rest` were not started. With a device written
/// a refusal of the next one still exits as a failure (the run changed a
/// board), and what the failed one was left as is said in the message.
fn stopped(
    mut f: Failure,
    name: &str,
    written: &[impl AsRef<str>],
    rest: &[String],
    w: &Words,
) -> Failure {
    let written: Vec<&str> = written.iter().map(AsRef::as_ref).collect();
    if written.is_empty() {
        if !rest.is_empty() {
            f.message = Box::new((*f.message).detail(format!("not started: {}", rest.join(", "))));
        }
        return f;
    }
    let mut m = *f.message;
    if let Some(n) = f.nothing.take() {
        m = m.detail(format!("{} ({name}).", n.trim_end_matches('.')));
    }
    m = m.detail(format!("{}: {}", w.done, written.join(", ")));
    if !rest.is_empty() {
        m = m.detail(format!("not started: {}", rest.join(", ")));
    }
    f.message = Box::new(m);
    if f.kind == ExitKind::Refused {
        f.kind = ExitKind::Failed;
    }
    f
}

/// The whole printer's backup (`ks-fw backup --config C --out DIR/`): every
/// plan carries its own [`crate::Request::backup`] (`DIR/<device>.bin`).
/// Files that exist already are named once, before any board is touched:
/// replaced after one question on a terminal or with `--yes` (the plans'
/// `yes`), otherwise refused. Then every device is pre-checked (the
/// directory must take a file), and each read in [`flash_order`].
pub fn backup_every(plans: &[FlashPlan], env: &mut dyn Env) -> Result<Vec<String>, Failure> {
    backup_every_with(plans, env, backup_check, crate::backup)
}

/// [`backup_every`] with its two steps given (tests).
pub(crate) fn backup_every_with(
    plans: &[FlashPlan],
    env: &mut dyn Env,
    check: Step,
    write: Step,
) -> Result<Vec<String>, Failure> {
    let mut existing: Vec<String> = Vec::new();
    for p in plans {
        let Some(spec) = &p.request.backup else {
            return Err(Failure::refused(format!("{}: not a backup plan", p.name())));
        };
        let f = crate::backup::Files::of(&spec.out).map_err(Failure::refused)?;
        existing.extend(
            [&f.bin, &f.record, &f.partial_bin, &f.partial_record]
                .into_iter()
                .filter(|x| std::fs::symlink_metadata(x).is_ok())
                .map(|x| x.display().to_string()),
        );
    }
    if !existing.is_empty() {
        let yes = plans.iter().all(|p| p.request.yes);
        if yes {
            env.notice(&format!(
                "Overwriting {} (--yes) once each read is complete",
                existing.join(", ")
            ));
        } else if env.interactive() {
            env.notice(&format!(
                "{} already exist: each device's backup replaces its files once its read is complete",
                existing.join(", ")
            ));
            if !env.confirm("Overwrite?") {
                return Err(Failure::refused("not overwritten"));
            }
        } else {
            return Err(Failure::refused(
                Message::error(format!(
                    "{} already exist and there is no terminal to ask whether to overwrite",
                    existing.join(", ")
                ))
                .help("name another --out directory, or give --yes to overwrite"),
            ));
        }
        for p in plans {
            if let Some(spec) = &p.request.backup {
                spec.overwrite_approved.set(true);
            }
        }
    }
    sequence(plans, env, check, write, &BACKUP)
}

/// The pre-check of one device's backup: its directory takes a file, then
/// the flash's checks.
fn backup_check(p: &FlashPlan, env: &mut dyn Env) -> Result<String, Failure> {
    if let Some(spec) = &p.request.backup {
        crate::backup::probe_dir(&spec.out)?;
    }
    crate::precheck(p, env)
}

/// The whole printer's restore (`ks-fw restore --config C [DIR]`): every
/// plan carries its own [`crate::Request::restore`]. The pairs are listed
/// (with `skipped`, the devices without one) before one question on a
/// terminal, or `--yes` (the plans' `yes`; without a terminal and without
/// it, refused); that answer stands for each device's own plain question,
/// while an unknown state or an unchecked identity is still asked. Then
/// every device is pre-checked, and each restored in [`flash_order`].
pub fn restore_every(
    plans: &[FlashPlan],
    skipped: &[String],
    env: &mut dyn Env,
) -> Result<Vec<String>, Failure> {
    restore_every_with(plans, skipped, env, crate::precheck, crate::restore)
}

/// [`restore_every`] with its two steps given (tests).
pub(crate) fn restore_every_with(
    plans: &[FlashPlan],
    skipped: &[String],
    env: &mut dyn Env,
    check: Step,
    write: Step,
) -> Result<Vec<String>, Failure> {
    let order = flash_order(plans);
    let mut lines = Vec::new();
    for &i in &order {
        let p = &plans[i];
        let Some(spec) = &p.request.restore else {
            return Err(Failure::refused(format!(
                "{}: not a restore plan",
                p.name()
            )));
        };
        lines.push(format!(
            "{}: {} ({} bytes, {}, taken {})",
            p.name(),
            spec.bin.display(),
            spec.data.len(),
            crate::restore::ran_text(&spec.record.ran),
            spec.record.taken
        ));
    }
    env.gap();
    env.line(&format!(
        "Restoring {} devices, in this order:",
        lines.len()
    ));
    for l in &lines {
        env.line(&format!("  {l}"));
    }
    for s in skipped {
        env.line(&format!("  {s}: skipped, no backup"));
    }
    let yes = plans.iter().all(|p| p.request.yes);
    if !yes {
        if !env.interactive() {
            return Err(Failure::refused(
                Message::error(
                    "the restore of every device is not confirmed and there is no terminal to ask",
                )
                .help("run it on a terminal, or give --yes"),
            ));
        }
        if !crate::confirm::go_ahead(env) {
            return Err(Failure::refused("not confirmed"));
        }
    }
    // The answer stands for each board's plain question only: the plans
    // keep their own --yes, so an unknown state, an unchecked identity and
    // a board's warnings before its reset are still asked per board.
    let confirmed: Vec<FlashPlan> = plans
        .iter()
        .map(|p| {
            let mut q = p.clone();
            if let Some(s) = &mut q.request.restore {
                s.confirmed = true;
            }
            q
        })
        .collect();
    sequence(&confirmed, env, check, write, &RESTORE)
}
