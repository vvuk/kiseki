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
        bridge: f.bridge.clone(),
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
        // The contents too: the build hash is the config's, and the daemon
        // compares two dry runs to see whether the image changed.
        let sha = kiseki_flash::backup::sha256_hex(&bytes);
        let line = match note {
            None => format!(
                "elf hash: {hash}, the build hash this config resolves to: it may be flashed\n"
            ),
            Some(n) => format!("elf hash: {hash}: it may be flashed; {n}\n"),
        };
        format!("{line}elf file: sha256 {sha}\n")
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

/// The automatic backup of `device` in `dir` that a restore takes: the
/// newest `<device>-<YYYYMMDDTHHMMSSZ>.bin` that is a complete pair
/// ([`kiseki_flash::restore::load`]) recorded as firmware other than
/// Kiseki (Klipper or another); without one, the newest complete pair of a
/// board that was already waiting in Katapult (what it ran is not known).
/// A newer damaged or half pair, or one recorded as Kiseki, is skipped, and said
/// in the second part (its file and why). A partial backup's name never
/// matches.
pub fn newest_backup(
    dir: &std::path::Path,
    device: &str,
) -> (Option<std::path::PathBuf>, Vec<String>) {
    use kiseki_flash::backup::Ran;
    let mut skipped = Vec::new();
    let mut waiting = None;
    let mut all = stamped_backups(dir, device);
    all.sort_unstable_by(|a, b| b.cmp(a));
    for (_, p) in all {
        let why = match kiseki_flash::restore::load(&p) {
            Err(e) => e.message.text.clone(),
            Ok(s) => match s.record.ran {
                Ran::Klipper { .. } | Ran::Other { .. } => return (Some(p), skipped),
                Ran::Kiseki { .. } => "recorded as a Kiseki image".into(),
                Ran::Unknown { .. } => {
                    waiting.get_or_insert((p, skipped.len()));
                    continue;
                }
            },
        };
        skipped.push(format!("{}: {why}", p.display()));
    }
    // Only what is newer than the one taken was passed over.
    let waiting = waiting.map(|(p, newer)| {
        skipped.truncate(newer);
        p
    });
    (waiting, skipped)
}

/// Every `<device>-<YYYYMMDDTHHMMSSZ>.bin` in `dir`, with its stamp.
fn stamped_backups(dir: &std::path::Path, device: &str) -> Vec<(String, std::path::PathBuf)> {
    let stamp = |s: &str| {
        let b = s.as_bytes();
        b.len() == 16
            && b[8] == b'T'
            && b[15] == b'Z'
            && b[..8].iter().chain(&b[9..15]).all(u8::is_ascii_digit)
    };
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    rd.filter_map(Result::ok)
        .filter_map(|e| {
            let n = e.file_name().into_string().ok()?;
            let s = n
                .strip_prefix(device)?
                .strip_prefix('-')?
                .strip_suffix(".bin")?;
            stamp(s).then(|| (s.to_string(), e.path()))
        })
        .collect()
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

    /// A complete automatic backup pair `<device>-<stamp>` in `d`, recorded
    /// as having run `ran`.
    fn pair(d: &Path, stem: &str, ran: kiseki_flash::backup::Ran) {
        use kiseki_flash::backup::{BackupRecord, LinkRec, sha256_hex};
        let data = vec![0x5A; 64];
        let rec = BackupRecord {
            taken: "2026-12-19T10:22:31Z".into(),
            tool: "ks-fw test".into(),
            device: Some("tool".into()),
            config: None,
            board: "b".into(),
            chip: "STM32G0B1RE".into(),
            family: "stm32g0b1".into(),
            katapult: kiseki_flash::katapult::proto::ConnectInfo {
                protocol: 0x010000,
                app_start: 0x0800_2000,
                block_size: 64,
                mcu: "stm32g0b1xx".into(),
                version: "v0.0.1".into(),
            },
            link: LinkRec::Uart {
                path: "/dev/ttyS1".into(),
                baud: 250_000,
            },
            uid_hash: None,
            ran,
            length: 64,
            sha256: sha256_hex(&data),
            window_end: 0x0808_0000,
            stopped: None,
        };
        kiseki_flash::backup::store_pair(
            &d.join(format!("{stem}.bin")),
            &d.join(format!("{stem}.backup.kdl")),
            &data,
            &rec.to_kdl(),
            true,
        )
        .unwrap_or_default();
    }

    /// The automatic backup a restore takes: the newest complete pair
    /// recorded as other firmware, else the newest taken of a board waiting
    /// in Katapult. A half pair and one recorded as Kiseki are passed over,
    /// each named with why. Another device's (a name that starts the same)
    /// and partial ones are not considered.
    #[test]
    fn the_newest_automatic_backup() {
        use kiseki_flash::backup::Ran;
        let d = std::env::temp_dir().join(format!("kiseki-newest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap_or_default();
        let klipper = || Ran::Klipper {
            evidence: "t".into(),
            version: None,
            mcu: None,
        };
        pair(&d, "tool-20261219T102231Z", klipper());
        pair(&d, "tool-20261220T080000Z", klipper());
        pair(
            &d,
            "tool-20261221T080000Z",
            Ran::Unknown {
                evidence: "t".into(),
            },
        );
        pair(
            &d,
            "tool-20261222T080000Z",
            Ran::Kiseki {
                device_id: "tool".into(),
                build_hash: 1,
                image_id: Default::default(),
            },
        );
        pair(&d, "tool-head-20261226T080000Z", klipper());
        pair(&d, "main-20261224T080000Z", klipper());
        for f in [
            "tool-20261223T080000Z.bin",
            "tool-20261225T080000Z.partial.bin",
        ] {
            std::fs::write(d.join(f), b"").unwrap_or_default();
        }
        let (got, passed) = super::newest_backup(&d, "tool");
        assert_eq!(got, Some(d.join("tool-20261220T080000Z.bin")));
        assert_eq!(passed.len(), 2, "{passed:?}");
        assert!(
            passed[0].contains("20261223T080000Z.bin") && passed[0].contains("partner"),
            "{passed:?}"
        );
        assert!(passed[1].contains("as a Kiseki image"), "{passed:?}");
        for t in ["20261218T080000Z", "20261219T080000Z"] {
            pair(
                &d,
                &format!("eddy-{t}"),
                Ran::Unknown {
                    evidence: "t".into(),
                },
            );
        }
        // An older half pair is not mentioned.
        std::fs::write(d.join("eddy-20261217T080000Z.bin"), b"").unwrap_or_default();
        assert_eq!(
            super::newest_backup(&d, "eddy"),
            (Some(d.join("eddy-20261219T080000Z.bin")), Vec::new())
        );
        assert_eq!(super::newest_backup(&d, "none"), (None, Vec::new()));
        let _ = std::fs::remove_dir_all(&d);
    }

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
