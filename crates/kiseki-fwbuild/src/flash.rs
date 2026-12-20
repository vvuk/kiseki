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
        auto_backup: a.auto_backup.clone(),
        no_backup: a.no_backup,
        klipper_baud: a.klipper_baud,
        restore: None,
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

/// The automatic backup's directory: `--backup-dir` (relative to `cwd`);
/// with a printer config `C`, `<dir of C>/<stem of C>/backups/`; else
/// `<data>/firmware-backups/`.
pub fn backup_dir(
    given: Option<&str>,
    config: Option<&std::path::Path>,
    cwd: &std::path::Path,
    data: &std::path::Path,
) -> std::path::PathBuf {
    if let Some(d) = given {
        return cwd.join(d);
    }
    match config {
        Some(c) => {
            let c = cwd.join(c);
            let stem = c.file_stem().map(|s| s.to_os_string()).unwrap_or_default();
            c.parent()
                .unwrap_or(std::path::Path::new("."))
                .join(stem)
                .join("backups")
        }
        None => data.join("firmware-backups"),
    }
}

/// `flash`'s automatic backup ([`kiseki_flash::AutoBackup`]), unless
/// `--no-backup`, `debug-run` or `backup`.
pub fn auto_backup(
    a: &crate::args::Args,
    cwd: &std::path::Path,
    data: &std::path::Path,
    taken: String,
) -> Option<kiseki_flash::AutoBackup> {
    let f = a.flash.as_ref()?;
    if a.backup.is_some() || a.restore.is_some() || f.run || f.no_backup {
        return None;
    }
    let config = (!a.board_mode && !a.test_mode).then(|| std::path::Path::new(&a.input));
    Some(kiseki_flash::AutoBackup {
        dir: backup_dir(f.backup_dir.as_deref(), config, cwd, data),
        taken,
        tool: format!("ks-fw {}", env!("CARGO_PKG_VERSION")),
        config: config
            .and_then(std::path::Path::file_name)
            .map(|n| n.to_string_lossy().into_owned()),
    })
}

#[cfg(test)]
mod tests {
    use super::backup_dir;
    use std::path::Path;

    #[test]
    fn the_backup_directory() {
        let cwd = Path::new("/work");
        let data = Path::new("/data/kiseki");
        // beside the config, under its stem
        assert_eq!(
            backup_dir(
                None,
                Some(Path::new("configs/machines/bigfoot.kdl")),
                cwd,
                data
            ),
            Path::new("/work/configs/machines/bigfoot/backups")
        );
        assert_eq!(
            backup_dir(None, Some(Path::new("/etc/kiseki/printer.kdl")), cwd, data),
            Path::new("/etc/kiseki/printer/backups")
        );
        // no config: the data directory
        assert_eq!(
            backup_dir(None, None, cwd, data),
            Path::new("/data/kiseki/firmware-backups")
        );
        // --backup-dir wins, relative to the caller
        assert_eq!(
            backup_dir(Some("b"), Some(Path::new("p.kdl")), cwd, data),
            Path::new("/work/b")
        );
        assert_eq!(backup_dir(Some("/abs"), None, cwd, data), Path::new("/abs"));
    }
}
