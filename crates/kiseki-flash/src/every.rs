// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Every device of a printer config in one run (`ks-fw flash` without
//! `--device`, K-735): every device pre-checked ([`crate::precheck`])
//! before the first is written, then each flashed in turn
//! ([`crate::flash`], its own confirmation and every refusal included),
//! CAN devices first, stopping at the first failure.

use crate::{Env, ExitKind, Failure, FlashPlan, LinkClass};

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
/// be a USB board of the same config), then the rest; each group in the
/// order given.
pub fn flash_order(plans: &[FlashPlan]) -> Vec<usize> {
    let can = |p: &FlashPlan| p.target.link == LinkClass::Can;
    let first = (0..plans.len()).filter(|&i| can(&plans[i]));
    let rest = (0..plans.len()).filter(|&i| !can(&plans[i]));
    first.chain(rest).collect()
}

/// Pre-check every plan, then flash each in [`flash_order`]. `Ok` is one
/// success line per device, in that order. A failure says which devices
/// were written and which were not.
pub fn flash_every(plans: &[FlashPlan], env: &mut dyn Env) -> Result<Vec<String>, Failure> {
    sequence(plans, env, crate::precheck, crate::flash)
}

pub(crate) type Step = fn(&FlashPlan, &mut dyn Env) -> Result<String, Failure>;

/// [`flash_every`] with its two steps given (tests).
pub(crate) fn sequence(
    plans: &[FlashPlan],
    env: &mut dyn Env,
    check: Step,
    write: Step,
) -> Result<Vec<String>, Failure> {
    let order = flash_order(plans);
    let n = order.len();
    let names: Vec<String> = order.iter().map(|&i| plans[i].name()).collect();
    env.gap();
    env.line(&format!(
        "Checking {n} devices before any is written: {}",
        names.join(", ")
    ));
    for &i in &order {
        if let Err(f) = check(&plans[i], env) {
            return Err(before_any(alone(f, &plans[i].name()), &names));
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
                before_any(f, &names)
            } else {
                stopped(f, &names[k], &names[..k], &names[k..])
            });
        }
        env.gap();
        env.line(&format!("Flashing {} ({} of {n})", names[k], k + 1));
        match write(&plans[i], env) {
            Ok(line) => {
                env.line(&line);
                done.push(line);
            }
            Err(f) => return Err(stopped(f, &names[k], &names[..k], &names[k + 1..])),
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

/// A pre-check failed: no device was written.
fn before_any(mut f: Failure, names: &[String]) -> Failure {
    f.message = Box::new((*f.message).detail(format!("not written: {}", names.join(", "))));
    if f.kind == ExitKind::Refused {
        f.nothing = Some("No device was written.");
    }
    f
}

/// Device `name` failed (or the run was interrupted before it) after
/// `written` were written; `rest` were not started. With a device written
/// a refusal of the next one still exits as a failure (the run changed a
/// board), and what the failed one was left as is said in the message.
fn stopped(mut f: Failure, name: &str, written: &[impl AsRef<str>], rest: &[String]) -> Failure {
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
    m = m.detail(format!("written: {}", written.join(", ")));
    if !rest.is_empty() {
        m = m.detail(format!("not started: {}", rest.join(", ")));
    }
    f.message = Box::new(m);
    if f.kind == ExitKind::Refused {
        f.kind = ExitKind::Failed;
    }
    f
}
