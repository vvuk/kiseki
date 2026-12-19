// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `flash` and `debug-run`: the build's image handed to the flash step (`kiseki-flash`).

use crate::args::FlashArgs;
use crate::plan::Plan;
use kiseki_flash::{Failure, FlashPlan, LinkClass, Method, Request, Target};

/// The flash step's target: this run's image and the device it is for.
pub fn target(p: &Plan) -> Target {
    let f = &p.flash;
    Target {
        device: f.device.clone(),
        id: f.id.clone(),
        previous_id: f.previous_id.clone(),
        chip_suffix: f.chip_suffix,
        config_path: f.config_path.clone(),
        link: match f.link_kind {
            "can" => LinkClass::Can,
            "uart" => LinkClass::Uart,
            _ => LinkClass::Usb,
        },
        board: p.board_id.clone(),
        chip: f.chip.clone(),
        rp2040: f.rp2040,
        bootloader: f.bootloader.clone(),
        elf: p.elf.clone(),
        app_start: f.app_start,
        flash_end: f.flash_end,
        build_hash: p.build_hash,
        can_interface: f.can_interface.clone(),
        can_bitrate: f.can_bitrate,
        uart_baud: f.uart_baud,
        katapult_baud: f.katapult_baud,
        prebuilt: p.prebuilt,
    }
}

/// The request from the flags (the values were checked by the parser).
pub fn request(a: &FlashArgs) -> Request {
    Request {
        method: a.method.as_deref().and_then(Method::parse),
        port: a.port.clone(),
        probe: a.probe.clone(),
        force_release: a.force_release,
        allow_link_change: a.allow_link_change,
        force_firmware_change: a.force_firmware_change,
        yes: a.yes,
        dead_board: a.dead_board,
        accept_unknown_state: a.accept_unknown_state,
        usb_path: a.usb_path.clone(),
        uf2_dir: a.uf2_dir.clone().map(std::path::PathBuf::from),
        katapult_uuid: a.katapult_uuid,
        can_interface: a.can_interface.clone(),
        run: a.run,
        staged: false,
        backup: None,
    }
}

/// The flash plan of this build (refusals that need no board come here,
/// before anything is built).
pub fn plan(p: &Plan, a: &FlashArgs) -> Result<FlashPlan, Failure> {
    kiseki_flash::plan(target(p), request(a))
}

/// [`plan`] of one device of `flash` without `--device` (K-735):
/// `--can-interface` applies to the CAN devices of the run, and is not
/// given to the others (a USB main board with a CAN toolhead would refuse
/// it).
pub fn plan_every(p: &Plan, a: &FlashArgs) -> Result<FlashPlan, Failure> {
    let t = target(p);
    let mut r = request(a);
    if t.link != kiseki_flash::LinkClass::Can {
        r.can_interface = None;
    }
    kiseki_flash::plan(t, r)
}

/// `--elf`: the prebuilt image's identity against this plan, before anything
/// is touched ([`kiseki_flash::check_prebuilt`]; the flash step checks it
/// again). `Ok` is the line shown; `full` gives the `--dry-run` wording
/// and the terse line otherwise. The line holds styles (a stream strips
/// them; `--print` callers use [`kiseki_term::plain`]).
pub fn check_elf(p: &Plan, a: &FlashArgs, full: bool) -> Result<String, Failure> {
    let bytes = std::fs::read(&p.elf).map_err(|e| Failure {
        kind: kiseki_flash::ExitKind::Refused,
        message: Box::new(format!("{}: {e}", p.elf.display()).into()),
        nothing: Some(kiseki_flash::NOTHING_TOUCHED),
    })?;
    let (h, note) = kiseki_flash::check_prebuilt(&target(p), &bytes, &request(a))?;
    let hash = kiseki_term::bold(format!("{h:#018x}")).to_string();
    Ok(if full {
        match note {
            None => format!(
                "elf hash: {hash}, the build hash this config resolves to: it may be flashed\n"
            ),
            Some(n) => format!("elf hash: {hash}: it may be flashed; {n}\n"),
        }
    } else {
        match note {
            None => format!("elf hash: {hash}\n"),
            Some(n) => format!("elf hash: {hash}\n{}\n", kiseki_term::notice(&n)),
        }
    })
}
