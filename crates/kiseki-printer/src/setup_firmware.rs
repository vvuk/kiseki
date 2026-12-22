// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `setup.firmware.status`: per device of the printer config on disk, the
//! build it needs (the derived firmware options and build hash, as
//! `ks-fw` derives them: [`kiseki_config::firmware_options`]), what the
//! device reported at the last bring-up and whether that matches, whether
//! an image for the build is saved, and the flash methods for its board
//! and link; whether the daemon can run `ks-fw` and whether this computer
//! looks able to build firmware.
//!
//! * The config is loaded from disk for each answer, without the
//!   simulator's adjustments: what `ks-fw --config` would read. A config
//!   that does not load gives no devices and its first error.
//! * What a device runs comes from the daemon ([`Observed`]): the build
//!   hash each device reported when the running session came up, or the
//!   one a refused bring-up named (`BoardMismatch`). A simulated device
//!   reports the hash its config implies (so it matches), unless the
//!   daemon was started with `--sim-firmware-mismatch` for it.
//! * The saved image is looked for by name only, as `ks-fw` stores it:
//!   `<data>/firmware-builds/<release>/<board>-<device>-<hash>.elf`. `ks-fw
//!   flash` compares the image's full key (firmware source, cargo
//!   arguments) before using it, so a saved image can still be rebuilt.
//!   A checkout keeps no saved images.
//! * In a deploy tree a device's image is the one in its `fw/` that matches
//!   by name, as `ks-fw flash` finds it there
//!   (`kiseki_config::search::deployed_image`).
//! * The flash methods follow `ks-fw`'s own choice (the bootloader and
//!   link, `kiseki_flash::choose_method`) and the alternatives
//!   `docs/user/05-flashing.md` "Choosing a method" names. The daemon
//!   does not link the flasher, so the rule is written here again; the
//!   tests hold it to that chapter's table.
//! * The toolchain answer is a look, not a probe: `cargo` on the daemon's
//!   `PATH` and the firmware sources present (a release package's `fw/`,
//!   or the checkout the daemon was built in). Installed targets are not
//!   checked.

use crate::setup::Setup;
use kiseki_api::setup::{ConfigKind, OptionSummary};
use kiseki_api::setup_firmware::{FirmwareStatus, FlashMethod, FwDevice};
use kiseki_board::build_target::ChipFamily;
use kiseki_board::model::Bootloader;
use kiseki_config::{LinkClass, PrinterConfig};
use std::path::{Path, PathBuf};

/// The directory of saved images under the data directory (`ks-fw`'s
/// `saved::DIR`).
pub const SAVED_DIR: &str = "firmware-builds";

/// What the daemon knows of the host's firmware tools (`ks-printer
/// serve` sets it once).
#[derive(Clone, Debug, Default)]
pub struct FwHost {
    /// The `ks-fw` the daemon runs, if any.
    pub tool: Option<PathBuf>,
    /// Where it came from: `package`, `deploy` or `option` (`--fw-tool`).
    pub tool_from: Option<&'static str>,
    /// The data directory `ks-fw` stores saved images under (the
    /// daemon's, given to its children as `KISEKI_DATA`).
    pub data: Option<PathBuf>,
    /// The daemon simulates its devices (`--sim`).
    pub sim: bool,
    /// How the daemon flashes a device itself (`setup.flash.*`).
    pub flash: crate::setup_flash::FlashOptions,
}

/// What the daemon saw of the devices.
#[derive(Clone, Debug, Default)]
pub struct Observed {
    /// A device session is up.
    pub session: bool,
    /// Per device of the running session: name, reported build hash and
    /// image id.
    pub devices: Vec<SeenDevice>,
    /// The last bring-up was refused for a device whose image was not
    /// built for the config.
    pub mismatch: Option<Mismatch>,
}

/// A device of the running session.
#[derive(Clone, Debug, PartialEq)]
pub struct SeenDevice {
    /// Config name.
    pub name: String,
    /// The build hash it reported at bring-up.
    pub build_hash: u64,
    /// The image id it reported (eight hex digits), if known.
    pub image_id: Option<String>,
    /// The build hash the session's config (the one applied) needed for
    /// it: differs from `build_hash` only when the machine was started
    /// with `allow_firmware_mismatch`.
    pub applied: u64,
}

/// A bring-up refused for an image not built for the config.
#[derive(Clone, Debug, PartialEq)]
pub struct Mismatch {
    /// Device name.
    pub device: String,
    /// The hash the config (as loaded then) implied.
    pub expected: u64,
    /// The hash the device reported.
    pub got: u64,
    /// What differs, one sentence.
    pub why: String,
}

/// A build hash other than `h` (`--sim-firmware-mismatch`).
pub fn other_build_hash(h: u64) -> u64 {
    h ^ 0x0000_0000_0000_0f0f
}

/// `p` absolute (against the daemon's working directory), as text: the
/// commands shown are run elsewhere.
fn absolute(p: &Path) -> String {
    kiseki_kdl::normalize_path(&std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()))
        .display()
        .to_string()
}

fn hex(h: u64) -> String {
    format!("{h:016x}")
}

/// `setup.firmware.status`.
pub fn status(setup: &Setup, seen: &Observed) -> FirmwareStatus {
    let host = setup.fw_host().cloned().unwrap_or_default();
    let o = setup.setup_options();
    let package = o.package.clone();
    let release = package.as_deref().and_then(release_dir);
    let saved_dir = match (&host.data, &release) {
        (Some(d), Some(r)) => Some(d.join(SAVED_DIR).join(r)),
        _ => None,
    };
    // A tool given with --fw-tool finds its images its own way.
    let deploy = o
        .deploy
        .as_deref()
        .filter(|_| package.is_none() && host.tool_from != Some("option"));
    let (toolchain, toolchain_note) = match deploy {
        Some(_) => (
            false,
            "a deploy has prebuilt images and no firmware source: build in the checkout and deploy again".into(),
        ),
        None => toolchain(package.as_deref()),
    };
    let mut st = FirmwareStatus {
        config: ConfigKind::Ok,
        config_path: setup.config_path().display().to_string(),
        problem: None,
        board_dirs: o.board_dirs.iter().map(|p| absolute(p)).collect(),
        include_dirs: o.include_dirs.iter().map(|p| absolute(p)).collect(),
        fw_tool: host.tool.as_ref().map(|p| p.display().to_string()),
        fw_tool_from: host.tool_from.map(String::from),
        package: package.is_some(),
        deploy: deploy.map(absolute),
        release,
        saved_dir: saved_dir.as_ref().map(|p| p.display().to_string()),
        data_dir: host.data.as_deref().map(absolute),
        toolchain,
        toolchain_note,
        sim: host.sim,
        session: seen.session,
        devices: Vec::new(),
        flash_job: None,
    };
    let (r, status) = setup.load_with(&Default::default());
    st.config = status.kind;
    match r {
        Ok(cfg) => {
            st.devices = devices(&cfg, seen, saved_dir.as_deref());
            if let Some(deploy) = deploy {
                for d in st.devices.iter_mut().filter(|d| !d.simulated) {
                    d.deployed_image = kiseki_config::search::deployed_image(deploy, &d.name)
                        .map(|p| absolute(&p));
                }
            }
            let refusals: Vec<Option<String>> = st
                .devices
                .iter()
                .map(|d| crate::setup_flash::refusal(&st, d, &host))
                .collect();
            for (d, r) in st.devices.iter_mut().zip(refusals) {
                d.flash_refusal = r;
            }
        }
        Err(_) => {
            st.problem = status.diagnostics.first().map(|d| match d.line {
                Some(l) => format!("{} line {l}: {}", d.path, d.message),
                None => d.message.clone(),
            });
        }
    }
    st
}

/// The devices of a config that loaded.
pub fn devices(cfg: &PrinterConfig, seen: &Observed, saved_dir: Option<&Path>) -> Vec<FwDevice> {
    let view = cfg.firmware_view();
    cfg.devices
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let build = cfg.expected_build(i);
            let resolved = d.board.resolve(&d.choices).ok();
            let mcu = resolved.as_ref().map_or(&d.board.mcu, |r| &r.mcu);
            let bootloader = match &mcu.bootloader {
                Bootloader::None => "none".to_string(),
                Bootloader::Kind { kind, .. } => kind.clone(),
            };
            // Nothing to build or flash: the page treats a process of this
            // host as it does a simulated device, with its own reason.
            let simulated = !d.has_image();
            let rp2040 = ChipFamily::of_chip(&mcu.chip) == Some(ChipFamily::Rp2040);
            let (methods, no_method) = if simulated {
                (
                    Vec::new(),
                    Some(
                        if matches!(d.link.transport, kiseki_config::Transport::Process) {
                            "a process of this host, started by ks-printer: there is nothing to flash"
                        } else {
                            "a simulated board or a `sim` link: there is nothing to flash"
                        }
                        .into(),
                    ),
                )
            } else {
                methods(
                    &bootloader,
                    d.link.kind,
                    &mcu.chip,
                    rp2040,
                    mcu.swd.is_some(),
                )
            };
            let options = kiseki_config::firmware_options::derive(&view, i)
                .map(|o| {
                    o.options
                        .into_iter()
                        .map(|(k, value, from)| OptionSummary {
                            key: k.file_name().to_string(),
                            value,
                            from,
                        })
                        .collect()
                })
                .unwrap_or_default();
            // What it runs: the session's report, else a refused bring-up's.
            let up = seen.devices.iter().find(|s| s.name == d.name);
            let refused = seen.mismatch.as_ref().filter(|m| m.device == d.name);
            let (running, image_id, why) = match (up, refused) {
                (Some(s), _) => (Some(s.build_hash), s.image_id.clone(), None),
                (None, Some(m)) => (Some(m.got), None, Some(m.why.clone())),
                (None, None) => (None, None, None),
            };
            let mismatch_allowed = up.is_some_and(|s| s.build_hash != s.applied);
            let (can_interface, can_bitrate) = match &d.link.transport {
                kiseki_config::Transport::Can {
                    interface, bitrate, ..
                } => (Some(interface.clone()), Some(*bitrate)),
                _ => (None, None),
            };
            let (saved_image, saved_path, imported) = match saved_dir {
                Some(dir) if !simulated => saved(dir, &d.board.id, &d.name, build.hash),
                _ => (false, None, None),
            };
            FwDevice {
                name: d.name.clone(),
                board: d.board.id.clone(),
                board_file: d.board_file.display().to_string(),
                chip: mcu.chip.clone(),
                bootloader,
                link: d.link.name.clone(),
                transport: d.link.transport.to_string(),
                can_interface,
                can_bitrate,
                simulated,
                methods,
                no_method,
                expected: hex(build.hash),
                options,
                unbuildable: build.error.clone(),
                running: running.map(hex),
                image_id,
                matches: running.map(|h| h == build.hash),
                mismatch_allowed,
                why,
                saved_image,
                saved_path,
                imported,
                deployed_image: None,
                flash_refusal: None,
            }
        })
        .collect()
}

/// The flash methods for a board's resolved bootloader and link, `ks-fw`'s
/// own choice first, and why it has none when it has none.
pub fn methods(
    bootloader: &str,
    link: LinkClass,
    chip: &str,
    rp2040: bool,
    swd: bool,
) -> (Vec<FlashMethod>, Option<String>) {
    let m = |id: &str, auto: bool| FlashMethod {
        id: id.into(),
        auto,
    };
    let mut out = Vec::new();
    let mut none = None;
    match (bootloader, link) {
        ("katapult", LinkClass::Usb) => out.push(m("katapult-usb", true)),
        ("katapult", LinkClass::Can) => out.push(m("katapult-can", true)),
        ("katapult", LinkClass::Uart) => {
            // The daemon holds the device's UART while it runs it, so the
            // flash is `ks-fw flash` with the daemon stopped.
            none = Some(
                "Katapult on a UART link: stop the daemon and flash with `ks-fw flash` on the printer's host \
                 (the daemon holds the port)"
                    .to_string(),
            );
        }
        ("none", LinkClass::Usb) if rp2040 => {
            out.push(m("rp2040-rom", true));
            out.push(m("uf2-copy", false));
        }
        ("none", LinkClass::Can) if rp2040 => {
            out.push(m("uf2-copy", false));
            none = Some(
                "an RP2040 is not flashed over CAN: hold BOOT while plugging the board into USB and copy \
                 the .uf2 file to the drive that appears"
                    .to_string(),
            );
        }
        ("none", _) if !rp2040 => out.push(m("probe-rs", true)),
        ("sd-card", _) => {
            none = Some(
                "the board is built for its SD-card bootloader: copy the image to the SD card \
                 as firmware.bin and power cycle"
                    .to_string(),
            );
        }
        (other, _) => {
            none = Some(format!(
                "no flash method for bootloader `{other}` on this link"
            ))
        }
    }
    // A debug probe: on a board with a debug header on USB (the tool finds
    // no CAN board for a probe flash), not on an STM32H750, whose image lies
    // beyond the flash probe-rs knows for that chip.
    let probe = swd
        && !rp2040
        && link == LinkClass::Usb
        && !chip.to_ascii_uppercase().starts_with("STM32H750");
    if probe && !out.iter().any(|x| x.id == "probe-rs") {
        out.push(m("probe-rs", false));
    }
    (out, none)
}

/// The release directory name of the package at `pkg` (`ks-fw`'s
/// `saved::release`): `<built date as YYYYMMDD>-<id>` from its `RELEASE`
/// file, characters other than letters, digits, `.`, `_` and `-` as `_`.
pub fn release_dir(pkg: &Path) -> Option<String> {
    release_dir_of(&std::fs::read_to_string(pkg.join("RELEASE")).ok()?)
}

/// [`release_dir`] of a `RELEASE` text.
pub fn release_dir_of(text: &str) -> Option<String> {
    let field = |name: &str| {
        text.lines().find_map(|l| {
            let (k, v) = l.split_once(char::is_whitespace)?;
            (k == name).then(|| v.trim()).filter(|v| !v.is_empty())
        })
    };
    let id = field("id")?;
    let built = field("built")?;
    let date: String = built.get(..10)?.chars().filter(|c| *c != '-').collect();
    if date.len() != 8 || !date.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(format!("{date}-{}", clean(id)))
}

fn clean(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// The saved image's file stem (`ks-fw`'s `saved::stem_of`).
pub fn stem(board: &str, device: &str, hash: u64) -> String {
    format!("{}-{}-{hash:016x}", clean(board), clean(device))
}

/// Whether `<dir>/<stem>.elf` is there, as `firmware-builds/<release>/<file>`,
/// and its key's `info imported` time.
fn saved(
    dir: &Path,
    board: &str,
    device: &str,
    hash: u64,
) -> (bool, Option<String>, Option<String>) {
    let s = stem(board, device, hash);
    let elf = dir.join(format!("{s}.elf"));
    if !elf.is_file() {
        return (false, None, None);
    }
    let release = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let imported = std::fs::read_to_string(dir.join(format!("{s}.key")))
        .ok()
        .and_then(|k| {
            k.lines().find_map(|l| {
                l.strip_prefix("info imported ")
                    .map(|v| v.trim().to_string())
            })
        });
    (
        true,
        Some(format!("{SAVED_DIR}/{release}/{s}.elf")),
        imported,
    )
}

/// Whether this computer looks able to build firmware, and why.
fn toolchain(package: Option<&Path>) -> (bool, String) {
    let cargo = std::env::var_os("PATH").and_then(|p| {
        std::env::split_paths(&p)
            .map(|d| d.join("cargo"))
            .find(|c| c.is_file())
    });
    let sources = match package {
        Some(p) => p.join("fw/Cargo.toml"),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fw/Cargo.toml"),
    };
    let sources_ok = sources.is_file();
    match (cargo, sources_ok) {
        (Some(c), true) => (
            true,
            format!(
                "cargo at {} and the firmware sources are here (the targets are not checked)",
                c.display()
            ),
        ),
        (None, true) => (
            false,
            "no cargo on the daemon's PATH: build on another machine".into(),
        ),
        (_, false) => (
            false,
            "the firmware sources are not on this computer: build on another machine".into(),
        ),
    }
}

/// The running session's devices as [`SeenDevice`]s; `cfg` is the
/// session's config (the build each device needed when it came up).
pub fn seen_devices(st: &kiseki_machine::Status, cfg: &PrinterConfig) -> Vec<SeenDevice> {
    st.devices
        .iter()
        .map(|d| SeenDevice {
            name: d.name.clone(),
            build_hash: d.build_hash,
            image_id: d.image_id.known().map(|_| d.image_id.to_string()),
            applied: cfg
                .devices
                .iter()
                .position(|c| c.name == d.name)
                .map_or(d.build_hash, |i| cfg.expected_build(i).hash),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(v: &[FlashMethod]) -> Vec<(&str, bool)> {
        v.iter().map(|m| (m.id.as_str(), m.auto)).collect()
    }

    /// `docs/user/05-flashing.md` "Choosing a method": the table's boards.
    #[test]
    fn methods_follow_the_flashing_chapter() {
        let usb = LinkClass::Usb;
        let can = LinkClass::Can;
        // SKR Mini E3 V3.0, Octopus H723, Manta M8P: Katapult over USB, a
        // debug probe as the alternative.
        let (m, none) = methods("katapult", usb, "STM32G0B1RE", false, true);
        assert_eq!(ids(&m), [("katapult-usb", true), ("probe-rs", false)]);
        assert!(none.is_none());
        // Sovol Zero main board (STM32H750): none.
        let (m, _) = methods("katapult", usb, "STM32H750VB", false, true);
        assert_eq!(ids(&m), [("katapult-usb", true)]);
        // The H743, the same die: probe-rs knows its 2 MiB.
        let (m, _) = methods("katapult", usb, "STM32H743VI", false, true);
        assert_eq!(ids(&m), [("katapult-usb", true), ("probe-rs", false)]);
        // EBB36, Sovol Zero toolhead: Katapult over CAN, none.
        let (m, _) = methods("katapult", can, "STM32G0B1CB", false, true);
        assert_eq!(ids(&m), [("katapult-can", true)]);
        // Eddy USB: the RP2040 ROM, copying a UF2 file.
        let (m, _) = methods("none", usb, "RP2040", true, false);
        assert_eq!(ids(&m), [("rp2040-rom", true), ("uf2-copy", false)]);
        // The same board on its CAN link: only the copy by hand.
        let (m, none) = methods("none", can, "RP2040", true, false);
        assert_eq!(ids(&m), [("uf2-copy", false)]);
        assert!(none.unwrap().contains("BOOT"));
        // `bootloader "none"` on an STM32: only a probe.
        let (m, _) = methods("none", usb, "STM32G0B1RE", false, true);
        assert_eq!(ids(&m), [("probe-rs", true)]);
        // Refusals of `ks-fw`'s choice.
        let (m, none) = methods("sd-card", usb, "STM32F407ZG", false, true);
        assert_eq!(ids(&m), [("probe-rs", false)]);
        assert!(none.unwrap().contains("SD card"));
        let (m, none) = methods("katapult", LinkClass::Uart, "STM32F103RC", false, false);
        assert!(m.is_empty());
        assert!(none.unwrap().contains("UART"));
    }

    #[test]
    fn release_dirs_and_stems_are_ks_fws() {
        assert_eq!(
            release_dir_of("id v0.9.0 rc/1\nbuilt 2026-12-15T21:04:00Z\n").as_deref(),
            Some("20261215-v0.9.0_rc_1")
        );
        assert_eq!(release_dir_of("id x\n"), None);
        assert_eq!(release_dir_of("id x\nbuilt 2026-1\n"), None);
        assert_eq!(
            stem("btt-skr-mini-e3-v3.0", "main", 0x3f2a),
            "btt-skr-mini-e3-v3.0-main-0000000000003f2a"
        );
        assert_ne!(other_build_hash(7), 7);
    }

    #[test]
    fn a_saved_image_is_found_by_name_with_its_import_time() {
        let d = std::env::temp_dir().join(format!("kiseki-fw-saved-{}", std::process::id()));
        let dir = d.join(SAVED_DIR).join("20261215-v1");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(saved(&dir, "b", "main", 5), (false, None, None));
        let s = stem("b", "main", 5);
        std::fs::write(dir.join(format!("{s}.elf")), "").unwrap();
        std::fs::write(
            dir.join(format!("{s}.key")),
            "kiseki saved image key 2\nboard b\ninfo imported 2026-12-15T21:04:00Z\n",
        )
        .unwrap();
        let (ok, path, imported) = saved(&dir, "b", "main", 5);
        assert!(ok);
        assert_eq!(
            path.as_deref(),
            Some("firmware-builds/20261215-v1/b-main-0000000000000005.elf")
        );
        assert_eq!(imported.as_deref(), Some("2026-12-15T21:04:00Z"));
        // Another build of the same device is not it.
        assert!(!saved(&dir, "b", "main", 6).0);
        let _ = std::fs::remove_dir_all(&d);
    }
}
