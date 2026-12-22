// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The firmware flash step (`docs/dev/11-build-system.md`, "Flashing").
//!
//! One library that `ks-fw flash` calls (and later the daemon): no command-line parsing here. The caller describes the
//! image and the device ([`Target`]) and what the user asked for
//! ([`Request`]); [`plan`] resolves that to a [`FlashPlan`] (a pure
//! function: the method, how the board will be found, what is checked, the
//! exact external commands), which [`FlashPlan::describe`] prints for
//! `--dry-run`; [`flash`] runs it against an [`Env`] (the system's, or a fake
//! in tests).
//!
//! The sequence of [`flash`]: take the identity locks of the old and the new
//! id (held to the end), find the board under `id`, then `previous-id` (or
//! the user's `--port`), Identify it, read its state where the schema allows,
//! refuse a moving board always and an energised or unknown one unless told
//! (`--force-release`), check the debug probe, write with `probe-rs download`,
//! reset with `probe-rs reset`, wait for the device under the new id,
//! Identify it and compare the build hash with the one this run built.
//! Success is reported only then.
//!
//! Only the `probe-rs` method is built (slice 1); the others resolve to an
//! error naming their slice, never to a silent fallback.

// Output goes through kiseki-term or `write!` to a stream, never `print!`:
// the macros panic on a closed pipe or a hangup (docs/development.md,
// "CLI messages").
#![warn(clippy::print_stdout, clippy::print_stderr)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod backup;
mod canflow;
mod confirm;
pub mod env;
mod every;
mod flow;
pub mod image;
pub mod katapult;
mod katflow;
pub mod klipper;
#[cfg(test)]
mod klipper_sim;
pub mod picoboot;
mod private;
pub mod probe;
pub mod restore;
mod rpflow;
mod uartflow;
pub mod usb;

pub use backup::{AutoBackup, BackupSpec, backup};
pub use env::{BoardState, Env, ExtCommand, Session, SystemEnv};
pub use every::{ONE_BOARD_FLAGS, backup_every, flash_every, flash_order, restore_every};
pub use flow::{flash, precheck};
pub use katflow::{check_connect, mcu_matches};
pub use restore::{RestoreSpec, restore};

use kiseki_term::Message;
use std::path::PathBuf;
use std::time::Duration;

/// Exit status of a flash run (proposal 4.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitKind {
    /// Flash or verify failure (the board was touched).
    Failed = 1,
    /// Refused before touching the board (safety, ambiguity, lock).
    Refused = 2,
    /// The board was left in its bootloader (not reachable in slice 1).
    InBootloader = 3,
}

/// The line `ks-fw` closes a refusal with when nothing was sent to the
/// board ([`Failure::nothing`]). The daemon reads it to tell what a flash
/// it ran left behind (`kiseki-printer`'s `setup_flash`).
pub const NOTHING_TOUCHED: &str = "Nothing was touched.";

/// The line `ks-fw` closes a refusal with when the board was reset (or its
/// node id set) but nothing was written: the old image is intact.
pub const NOTHING_WRITTEN: &str = "Nothing was written.";

/// Why a flash run did not succeed: the exit kind and the text for the user
/// (what happened, the board's likely state, how to recover).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// Exit kind.
    pub kind: ExitKind,
    /// The message (boxed: `Result<_, Failure>` is everywhere).
    pub message: Box<kiseki_term::Message>,
    /// What was left alone, printed once by the caller after the message
    /// (`ks-fw`'s `report()`): `Nothing was touched.` for a refusal before
    /// anything was sent, `Nothing was written.` for one after the board was
    /// reset or its node id set; `None` when the board was written to.
    pub nothing: Option<&'static str>,
}

impl Failure {
    pub(crate) fn refused(m: impl Into<kiseki_term::Message>) -> Self {
        Failure {
            kind: ExitKind::Refused,
            message: Box::new(m.into()),
            nothing: Some(NOTHING_TOUCHED),
        }
    }
    /// A refusal after the board was reset or its node id set: the old image
    /// is intact, but "nothing was touched" would be false.
    pub(crate) fn refused_written(m: impl Into<kiseki_term::Message>) -> Self {
        Failure {
            kind: ExitKind::Refused,
            message: Box::new(m.into()),
            nothing: Some(NOTHING_WRITTEN),
        }
    }
    pub(crate) fn failed(m: impl Into<kiseki_term::Message>) -> Self {
        Failure {
            kind: ExitKind::Failed,
            message: Box::new(m.into()),
            nothing: None,
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

/// A flash method (`--flash-method`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// A debug probe through the `probe-rs` program.
    ProbeRs,
    /// Katapult over the USB serial device, CAN or a UART.
    Katapult,
    /// The RP2040 ROM bootloader (PICOBOOT, slice 3).
    Rp2040Rom,
}

impl Method {
    /// The `--flash-method` spelling.
    pub fn name(self) -> &'static str {
        match self {
            Method::ProbeRs => "probe-rs",
            Method::Katapult => "katapult",
            Method::Rp2040Rom => "rp2040-rom",
        }
    }

    /// Parse a `--flash-method` value.
    pub fn parse(s: &str) -> Option<Method> {
        [Method::ProbeRs, Method::Katapult, Method::Rp2040Rom]
            .into_iter()
            .find(|m| m.name() == s)
    }
}

/// The physical kind of the device's link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkClass {
    /// USB CDC-ACM.
    Usb,
    /// CAN.
    Can,
    /// A UART.
    Uart,
}

/// The image and the device it is for, as the build resolved them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The config's device name (`None`: a board-mode build).
    pub device: Option<String>,
    /// The device id the image carries (`link id=`); `None` for a generic
    /// board or a config without one (chip-derived id).
    pub id: Option<String>,
    /// The config's `link previous-id=`.
    pub previous_id: Option<String>,
    /// The config's `link id-suffix="chip"`: the image carries the prefix
    /// of `id` and each board appends its chip suffix, so `id`
    /// (`<prefix>-xxxx`) is only this board's if its chip gives `xxxx`
    /// (checked before anything is touched wherever the chip is known:
    /// [`chip_suffix_mismatch`]).
    pub chip_suffix: bool,
    /// A fixed serial path from the config (`link "usb" path=`), if any.
    pub config_path: Option<String>,
    /// The link's kind.
    pub link: LinkClass,
    /// The board id (file stem).
    pub board: String,
    /// The board file's `mcu` chip (`STM32G0B1RE`): the probe-rs chip.
    pub chip: String,
    /// The chip is an RP2040.
    pub rp2040: bool,
    /// The resolved bootloader kind: `none`, `katapult`, `sd-card`, ...
    pub bootloader: String,
    /// The ELF to write.
    pub elf: PathBuf,
    /// Absolute address the image starts at: flash start plus the
    /// bootloader offset (the Katapult method writes from here and checks
    /// that Katapult reports the same).
    pub app_start: u32,
    /// End of the flash the bootloader can write (absolute, exclusive): the
    /// image must fit. `kiseki_board::model::Mcu::window_end_kib`, the one
    /// source of the writable window (the chip's flash end unless the
    /// bootloader writes less).
    pub flash_end: u32,
    /// The build hash the image reports (this run's).
    pub build_hash: u64,
    /// The config's CAN interface (`link "can" interface=`), for a CAN
    /// device.
    pub can_interface: Option<String>,
    /// The config's CAN bit rate (`bitrate=`), for discovery timeouts.
    pub can_bitrate: Option<u32>,
    /// The UART link's baud rate the image runs (`link "uart" baud=`, the
    /// `uart-baud` build option), for a UART device: the port is opened at
    /// it for the running image (and for Katapult unless `katapult_baud`
    /// names another rate).
    pub uart_baud: Option<u32>,
    /// The rate Katapult runs its UART at (the board file's
    /// `bootloader "katapult" baud=`), for a UART device; `None`: the same
    /// as `uart_baud`.
    pub katapult_baud: Option<u32>,
    /// The image was not built by this run (`ks-fw flash --elf`):
    /// [`flash`] first reads its build identity and checks it against
    /// `build_hash` ([`check_prebuilt`]), before anything is touched.
    pub prebuilt: bool,
    /// The CAN interface this device's image provides to the host (the
    /// config's `bridge ... interface=`): entering its bootloader removes
    /// that interface, so a run of every device takes this device last.
    pub bridge: Option<String>,
}

impl Target {
    /// The chip name every probe-rs call names (`build_target::probe_rs_chip`).
    pub fn probe_chip(&self) -> String {
        kiseki_board::build_target::probe_rs_chip(&self.chip).unwrap_or_else(|| self.chip.clone())
    }

    /// `probe-rs run` is told not to halt at the reset vector: the board
    /// has Katapult, which hands over to the application with a second
    /// reset. (The cost: early defmt lines may be lost.)
    pub fn behind_bootloader(&self) -> bool {
        self.bootloader == "katapult"
    }
}

/// What the user asked for (the flags of the flash step).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    /// `--flash-method`.
    pub method: Option<Method>,
    /// `--port TTY`: the board's serial device (overrides finding by id).
    pub port: Option<String>,
    /// `--probe VID:PID[:SERIAL]`.
    pub probe: Option<String>,
    /// `--force-release`: reset even with drivers enabled, after the
    /// warning. Does not cover an unknown state.
    pub force_release: bool,
    /// `--allow-link-change`: flash an image for another link kind than the
    /// one the board's image runs ([`firmware_change`]).
    pub allow_link_change: bool,
    /// `--force-firmware-change`: flash an image for another CPU, flash size
    /// or boot2, bootloader offset or board, and any link ([`firmware_change`]).
    pub force_firmware_change: bool,
    /// `--yes`: answer the "flash D now?" confirmation. When the board's
    /// identity is not checked, only together with the flag that named the
    /// target (`--probe`, `--usb-path`, `--uf2-dir`, `--port`; one rule for
    /// every method, `confirm.rs`). Never answers an unknown state.
    pub yes: bool,
    /// `--dead-board`: the board need not answer on its link (blank,
    /// crashed, not Kiseki); its state is then unknown.
    pub dead_board: bool,
    /// `--accept-unknown-state`: flash although the board's state could not
    /// be read (`--yes` and `--force-release` never cover that).
    pub accept_unknown_state: bool,
    /// `--usb-path 1-1.3`: an RP2040 already in its ROM bootloader on that
    /// USB port path (proposal 4.1 case 3).
    pub usb_path: Option<String>,
    /// `--uf2-dir DIR`: the RP2040's boot drive, mounted by the user
    /// there; the UF2 file is written to it (the `rp2040-rom` fallback).
    pub uf2_dir: Option<PathBuf>,
    /// `--katapult-uuid UUID`: a board already waiting in Katapult on CAN,
    /// named by its CAN UUID (wire order); its identity is not checked.
    pub katapult_uuid: Option<[u8; 6]>,
    /// `--can-interface IF`: the CAN interface (a board without a printer
    /// config; with one it must equal the config's).
    pub can_interface: Option<String>,
    /// `debug-run` (`ks-fw`): the probe-rs method's pre-flight
    /// unchanged, then `probe-rs run` in the foreground (the defmt log)
    /// instead of `probe-rs download`, the reset and the come-back check.
    pub run: bool,
    /// The prebuilt image is one this run built and saved (or a saved
    /// image of exactly this build, `ks-fw flash` without `--device`,
    /// K-735): its build hash must equal the plan's, any difference is
    /// refused ([`check_prebuilt`]). The file is read again at its write,
    /// after every other device; one replaced in that window is never
    /// written under a note.
    pub staged: bool,
    /// `ks-fw backup`: read the board's application area through Katapult
    /// into these files instead of writing an image ([`backup()`]); the
    /// board is selected and entered as for a flash. Nothing is written to
    /// the board.
    pub backup: Option<BackupSpec>,
    /// `ks-fw flash`: before the first block is written to a board that
    /// did not answer as Kiseki, read its firmware through the same
    /// Katapult session into a backup pair in this directory
    /// ([`backup::AutoBackup`]). `None`: no backup.
    pub auto_backup: Option<AutoBackup>,
    /// `--no-backup`: the backup was turned off; a notice says so before
    /// the confirmation of a board that would have been backed up.
    pub no_backup: bool,
    /// `--klipper-baud`: the rate Klipper's `identify` and bootloader
    /// request use on a UART (default: the link's `baud=`).
    pub klipper_baud: Option<u32>,
    /// `ks-fw restore`: write this backup pair through Katapult instead of
    /// an image ([`restore()`]); the board is selected and entered as for a
    /// flash.
    pub restore: Option<RestoreSpec>,
}

impl Request {
    /// A backup or a restore: no image is built or read, and the image's
    /// build hash is not compared with the board's.
    pub(crate) fn no_image(&self) -> bool {
        self.backup.is_some() || self.restore.is_some()
    }
}

/// The longest `probe-rs run` (`debug-run`): until the user stops it; a bound
/// only so the wait has one.
pub const RUN_TIMEOUT: Duration = Duration::from_secs(30 * 24 * 3600);

/// Timeouts of the run (PROPOSED values; tests shorten them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timeouts {
    /// Longest `probe-rs download`.
    pub download: Duration,
    /// Longest `probe-rs reset` and `probe-rs list`.
    pub short_tool: Duration,
    /// Wait for the device under its new id after the reset (proposal 4.4:
    /// 10 s USB).
    pub come_back: Duration,
    /// Poll interval of that wait and of the bootloader's appearance.
    pub poll: Duration,
    /// Wait for the bootloader's USB device after the entry request
    /// (Katapult).
    pub bootloader: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Timeouts {
            download: Duration::from_secs(300),
            short_tool: Duration::from_secs(30),
            come_back: Duration::from_secs(10),
            poll: Duration::from_millis(100),
            bootloader: Duration::from_secs(10),
        }
    }
}

/// How the board will be found before the flash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Finding {
    /// Under `/dev/serial/by-id` by its id, then its previous id.
    ById {
        /// The id.
        id: String,
        /// The previous id.
        previous: Option<String>,
    },
    /// On the serial device the user (or the config) named; Identify must
    /// give `id` or `previous-id` when the image has one.
    Port(String),
    /// On a CAN interface by Kiseki discovery under its id, then its
    /// previous id (slice 4).
    Can {
        /// Interface.
        interface: String,
        /// The id.
        id: String,
        /// The previous id.
        previous: Option<String>,
    },
    /// A board already waiting in Katapult on a CAN interface, named by
    /// `--katapult-uuid` (slice 4).
    KatapultUuid {
        /// Interface.
        interface: String,
        /// Its CAN UUID, wire order.
        uuid: [u8; 6],
    },
    /// Not looked for on its link at all (`run --dead-board` where the
    /// link cannot be reached: a CAN or UART link, or an image without a
    /// device id and no `--port`): the probe-only path, state and identity
    /// unknown, the `--dead-board` confirmation rules. `why` says why.
    ProbeOnly {
        /// Why the link is not used.
        why: String,
    },
}

/// A chip-suffixed target ([`Target::chip_suffix`]) against the chip
/// suffix of the board about to be written (`got`: from its `uid_hash`, or
/// from `--katapult-uuid`; `None`: the board has no chip id, so it would
/// come back as `<prefix>-none`): the wrong board is refused before
/// anything is touched. `source` says where `got` came from. `Ok` for a
/// target without the suffix.
pub fn chip_suffix_mismatch(t: &Target, got: Option<[u8; 4]>, source: &str) -> Result<(), Failure> {
    let Some(id) = t.id.as_deref().filter(|_| t.chip_suffix) else {
        return Ok(());
    };
    let Some((prefix, want)) = kiseki_proto::identity::split_chip_suffixed_id(id) else {
        return Ok(());
    };
    let got = got.unwrap_or(kiseki_proto::identity::NO_CHIP_SUFFIX);
    let got = String::from_utf8_lossy(&got).into_owned();
    if got == want {
        return Ok(());
    }
    let who = match &t.device {
        Some(d) => format!("device `{d}`"),
        None => format!("board {}", t.board),
    };
    Err(Failure::refused(
        Message::error(format!(
            "wrong board for {who}: its chip ({source}) gives the suffix `{got}`, so the image would come back as \
             `{prefix}-{got}`, not `{id}`"
        ))
        .help(format!(
            "flash the board whose Katapult CAN UUID starts with {want}, or name this one `id=\"{prefix}-{got}\"` in the config"
        )),
    ))
}

/// The `--dry-run` line of a chip-suffixed target: how the id it comes back
/// under is formed, and (with `--katapult-uuid`) the id that UUID gives.
fn chip_suffix_line(t: &Target, katapult_uuid: Option<&[u8; 6]>) -> Option<String> {
    let id = t.id.as_deref().filter(|_| t.chip_suffix)?;
    let (prefix, want) = kiseki_proto::identity::split_chip_suffixed_id(id)?;
    let mut l = format!(
        "  device id     `{id}`: the image carries prefix `{prefix}` and each board appends its chip suffix (the first 4 hex \
         digits of its Katapult CAN UUID); a board whose chip id gives another suffix than {want} is refused before anything is touched \
         when its chip id is known first (the running image's state, the UID read through the debug probe, --katapult-uuid). \
         A board already waiting in Katapult over USB (--port) shows no chip id: its suffix is checked only when it comes back, \
         and a wrong board is then reported as flashed"
    );
    if let Some(u) = katapult_uuid {
        let s = kiseki_proto::identity::chip_suffix_of_katapult_uuid(u);
        l.push_str(&format!(
            "\n                --katapult-uuid {}: comes back as `{prefix}-{}`",
            flow::hex(u),
            String::from_utf8_lossy(&s)
        ));
    }
    Some(l)
}

/// The flash-time tiers of a build-hash difference (user decision
/// 2026-12-10, K-622; `kiseki_board::build_word`) between `want`
/// (`want_label`, as "the image is for"; its board `board`) and `got`
/// (`got_label`, as "the board runs"). The tiers are symmetric. `Ok(None)`:
/// the same; `Ok(Some(n))`: a line to show and go on (a different config
/// hash; a link kind allowed by `--allow-link-change`; anything allowed by
/// `--force-firmware-change`); `Err(why)`: refused, naming the flag that
/// allows it. A hash from an older firmware (not in the current format)
/// cannot be compared and needs `--force-firmware-change` (user decision
/// 2026-12-10): every board flashed before the split needs it once.
pub fn firmware_change(
    want: u64,
    want_label: &str,
    board: &str,
    got: u64,
    got_label: &str,
    req: &Request,
) -> Result<Option<String>, Box<Message>> {
    use kiseki_board::build_word::{Difference, difference, explain};
    let d = difference(want, got);
    let why = || explain(want, want_label, Some(board), got, got_label, &[]);
    match d {
        Difference::None => Ok(None),
        Difference::Config => Ok(Some(format!("note: {}", why()))),
        Difference::LinkKind if req.allow_link_change || req.force_firmware_change => {
            Ok(Some(format!(
                "warning: {}; going on ({})",
                why(),
                if req.allow_link_change {
                    "--allow-link-change"
                } else {
                    "--force-firmware-change"
                }
            )))
        }
        Difference::LinkKind => Err(Box::new(
            Message::error(format!(
                "{}: after the flash the board answers only on the new link kind",
                why()
            ))
            .help("give --allow-link-change if that is intended"),
        )),
        Difference::Hardware | Difference::OldFormat if req.force_firmware_change => Ok(Some(
            format!("warning: {}; going on (--force-firmware-change)", why()),
        )),
        Difference::OldFormat => Err(Box::new(
            Message::error(format!(
                "{}: its CPU, flash, bootloader and link cannot be compared with the image's",
                why()
            ))
            .help("check that the image is for this board, then give --force-firmware-change once"),
        )),
        Difference::Hardware => Err(Box::new(
            Message::error(format!(
                "{}: an image for another CPU, flash size, bootloader or board may not start",
                why()
            ))
            .help("give --force-firmware-change if that is intended"),
        )),
    }
}

/// The `--dry-run` line of [`firmware_change`] against the running image.
pub(crate) fn firmware_change_line(req: &Request) -> String {
    format!(
        "  firmware      the image's build hash against the one the board runs: a different config hash is a note; \
         another link kind {}; another CPU, flash size or boot2, bootloader or board, or an older firmware's hash {}",
        if req.allow_link_change || req.force_firmware_change {
            "goes on after a warning"
        } else {
            "refused (--allow-link-change)"
        },
        if req.force_firmware_change {
            "goes on after a warning (--force-firmware-change)"
        } else {
            "refused (--force-firmware-change)"
        }
    )
}

/// The checks of a prebuilt image before anything is touched: the build
/// identity in its bytes (its [`image::BUILD_HASH_SYMBOL`] static, read from
/// the flat image from its lowest load address at the static's load address,
/// [`image::build_hash`]) is compared with the build hash this config and
/// device resolve to by the tiers of [`firmware_change`] (an ELF from an
/// older firmware needs `--force-firmware-change`), and the image must
/// start at the application start (so that flat image is the one written)
/// and fit the flash. `Ok` is the ELF's hash and the line to show when it
/// differs.
pub fn check_prebuilt(
    t: &Target,
    elf: &[u8],
    req: &Request,
) -> Result<(u64, Option<String>), Failure> {
    let path = t.elf.display();
    let who = match &t.device {
        Some(d) => format!("device `{d}` (board {})", t.board),
        None => format!("board {}", t.board),
    };
    let hash = image::build_hash(elf).map_err(|e| {
        Failure::refused(
            Message::error(format!("{path} carries no build identity: {e}"))
                .help("--elf takes an image built by `ks-fw`; rebuild it"),
        )
    })?;
    if req.staged && hash != t.build_hash {
        return Err(Failure::refused(
            Message::error(format!(
                "{path} has build hash {hash:#018x}, but this run saved {who}'s image with {:#018x}: the file was replaced",
                t.build_hash
            ))
            .help("run this again (each image is built and saved anew); keep other runs out of the directory"),
        ));
    }
    // The ELF is the image to write; the config's hash is the other side.
    let note = firmware_change(
        t.build_hash,
        "this config resolves to",
        &t.board,
        hash,
        "the ELF is",
        req,
    )
    .map_err(|why| {
        // The tier's own text and help go between the two.
        let m = Message::error(format!(
            "{path} has build hash {hash:#018x}, but {who} resolves to {:#018x}",
            t.build_hash
        ))
        .absorb(*why);
        Failure::refused(m.help(format!(
            "build the image for {who} from the same config and flags"
        )))
    })?;
    // On a UART link the port is opened at the config's rate, and the
    // image's rate (`uart-baud`) is part of its config hash, which the ELF
    // does not spell out: an image built from another config may run
    // another rate, and once written would answer at a rate no later flash
    // opens the port at.
    let note = match note {
        Some(n) if t.link == LinkClass::Uart && hash != t.build_hash => {
            let baud = t.uart_baud.unwrap_or(uartflow::DEFAULT_BAUD);
            if !req.force_firmware_change {
                return Err(Failure::refused(
                    Message::error(format!(
                        "{path} was built from another config than {who} resolves to (its config hash differs): on a UART \
                         link its rate cannot be checked, and an image that runs another rate than {baud} baud would come \
                         back where neither this config nor a later flash reaches it"
                    ))
                    .help(format!(
                        "build the image from this config, or give --force-firmware-change if its link runs at {baud} baud"
                    )),
                ));
            }
            Some(format!(
                "{n}\nwarning: on this UART link the image's rate is not checked: it must run at {baud} baud, the link's \
                 rate, at which the port is opened for the image (--force-firmware-change)"
            ))
        }
        n => n,
    };
    image::flat_binary(elf, t.app_start, t.flash_end)
        .map_err(|e| Failure::refused(format!("{path}: {e}")))?;
    Ok((hash, note))
}

/// The resolved flash step: what [`flash`] will do. Printed by `--dry-run`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlashPlan {
    /// The target.
    pub target: Target,
    /// The request.
    pub request: Request,
    /// The method.
    pub method: Method,
    /// Why this method.
    pub why: String,
    /// How the board is found.
    pub finding: Finding,
    /// The id the board must come back under (`None`: the id it answered
    /// with before the flash, for a generic image).
    pub new_id: Option<String>,
    /// Timeouts.
    pub timeouts: Timeouts,
    /// The image id the board must come back with (K-475): the one in the
    /// image written, read with it when the flash runs (`None` before
    /// that, and for an image from before the image id or never stamped:
    /// then not checked).
    pub image_id: Option<kiseki_proto::ImageId>,
}

impl FlashPlan {
    /// The device as the user knows it.
    pub fn name(&self) -> String {
        self.target
            .device
            .clone()
            .unwrap_or_else(|| format!("board {}", self.target.board))
    }

    /// The `probe-rs list` command.
    pub fn list_command(&self) -> ExtCommand {
        probe::list_command()
    }

    /// The `probe-rs download` command through the probe `probe` (the full
    /// selector of the one chosen from `list`).
    pub fn download_command(&self, probe: &str) -> ExtCommand {
        probe::download_command(&self.target.probe_chip(), probe, &self.target.elf)
    }

    /// The `probe-rs reset` command through `probe`.
    pub fn reset_command(&self, probe: &str) -> ExtCommand {
        probe::reset_command(&self.target.probe_chip(), probe)
    }

    /// The address of the chip's unique ID for the identity check, if the
    /// family has one in the debug port's memory map.
    pub fn uid_address(&self) -> Option<u32> {
        kiseki_board::build_target::ChipFamily::of_chip(&self.target.chip)
            .and_then(|f| f.uid_address())
    }

    /// The CAN interface of a CAN target (`--can-interface`, else the
    /// config's).
    pub fn can_interface(&self) -> Option<&str> {
        self.request
            .can_interface
            .as_deref()
            .or(self.target.can_interface.as_deref())
    }

    /// The plan as text (`--dry-run`): method, finding, checks, commands.
    pub fn describe(&self) -> String {
        if self.request.backup.is_some() {
            return backup::describe(self);
        }
        if let Some(spec) = &self.request.restore {
            return restore::describe(self, spec);
        }
        let mut s = self.describe_method();
        if let Some(l) = chip_suffix_line(&self.target, self.request.katapult_uuid.as_ref()) {
            // Before the closing "nothing is touched" line, where there is one.
            let at = s.rfind("  nothing is touched").unwrap_or(s.len());
            s.insert_str(at, &format!("{l}\n"));
        }
        if let Some(l) = backup::describe_auto(self) {
            let at = s.rfind("  nothing is touched").unwrap_or(s.len());
            s.insert_str(at, &format!("{l}\n"));
        }
        s
    }

    fn describe_method(&self) -> String {
        if self.method == Method::Katapult && self.target.link == LinkClass::Can {
            return canflow::describe(self);
        }
        if self.method == Method::Katapult && self.target.link == LinkClass::Uart {
            return uartflow::describe(self);
        }
        if self.method == Method::Katapult {
            return self.describe_katapult();
        }
        if self.method == Method::Rp2040Rom {
            return rpflow::describe(self);
        }
        let t = &self.target;
        let mut s = String::new();
        let mut line = |l: String| {
            s.push_str(&l);
            s.push('\n');
        };
        line(format!("flash plan for {}:", self.name()));
        line(format!(
            "  method        {} ({})",
            self.method.name(),
            self.why
        ));
        line(format!(
            "  image         {} (build hash {:#018x})",
            t.elf.display(),
            t.build_hash
        ));
        if self.request.run {
            line(
                "  run           after the checks below: the write as `flash`'s, then `probe-rs run` in the foreground (resets, streams the defmt log until stopped); no come-back check"
                    .into(),
            );
        }
        match &self.finding {
            Finding::ById { id, previous } => {
                line(format!(
                    "  find          Kiseki USB device `{id}` in /dev/serial/by-id{}",
                    previous
                        .as_ref()
                        .map(|p| format!(", else under its previous id `{p}`"))
                        .unwrap_or_default()
                ));
            }
            Finding::Port(p) => line(format!("  find          the Kiseki device on {p}")),
            Finding::ProbeOnly { why } => line(format!(
                "  find          not looked for on its link ({why}); --dead-board: through the debug probe only, state and identity unknown"
            )),
            // Never planned for probe-rs.
            Finding::Can { .. } | Finding::KatapultUuid { .. } => {}
        }
        if self.request.dead_board && !matches!(self.finding, Finding::ProbeOnly { .. }) {
            line(
                "                --dead-board: if it does not answer, flash it anyway (state unknown)"
                    .into(),
            );
        }
        let probe_only = matches!(self.finding, Finding::ProbeOnly { .. });
        if probe_only {
            line("  lock          none (the board is not looked for on its link)".into());
            line(format!(
                "  check         none: the state is unknown: {}",
                if self.request.accept_unknown_state {
                    "proceed after the warning (--accept-unknown-state)"
                } else {
                    "asks on a terminal, else refused (--accept-unknown-state)"
                }
            ));
        } else {
            let locks: Vec<String> = flow::identity_claims(self)
                .iter()
                .map(|c| match c {
                    kiseki_link::owner::Claim::UsbId(i) => format!("`{i}`"),
                    c => format!("{c:?}"),
                })
                .collect();
            line(format!(
                "  lock          {} for the whole run (refused while a daemon or another session owns it)",
                if locks.is_empty() {
                    "the serial device".to_string()
                } else {
                    format!("device id {}", locks.join(" and "))
                }
            ));
            line(firmware_change_line(&self.request));
            line("  check         Identify; on a matching schema (reads only, none restarts the board's host-loss timer):".into());
            line(
                "                every motor's enable and stream state, the chip UID's hash".into(),
            );
            line("                moving: refused (heaters are not checked: the probe halts the MCU and leaves them as they are)".into());
            line(format!(
                "                driver enabled: {}",
                if self.request.force_release {
                    "proceed after the warning (--force-release)"
                } else {
                    "refused (--force-release proceeds after the warning)"
                }
            ));
            line(format!(
                "                state unknown: {}",
                if self.request.accept_unknown_state {
                    "proceed after the warning (--accept-unknown-state)"
                } else {
                    "asks on a terminal, else refused (--accept-unknown-state)"
                }
            ));
        }
        let sel = self
            .request
            .probe
            .clone()
            .unwrap_or_else(|| "<chosen-probe>".into());
        line(format!(
            "  probe         exactly one debug probe{} (`{}`); chip {}; every later call names it in full",
            self.request
                .probe
                .as_ref()
                .map(|p| format!(", the one matching {p}"))
                .unwrap_or_default(),
            self.list_command().render(),
            t.probe_chip()
        ));
        match self.uid_address() {
            _ if probe_only => line(
                "  identity      not checked (nothing was reported over the link): a confirmation naming probe and chip".into(),
            ),
            Some(a) => line(format!(
                "  identity      {}: the UID through the probe must equal the one the board reported; a mismatch refuses",
                probe::read_uid_command(&t.probe_chip(), &sel, a).render()
            )),
            None => line(format!(
                "  identity      {} has no memory-mapped UID: not checked; a confirmation naming probe and chip is required",
                t.chip
            )),
        }
        line("                (not checked: the confirmation is required; --yes answers it only with --probe)".into());
        let private = if t.prebuilt {
            " (run on a private copy of the bytes checked at the start, not on this path)"
        } else {
            ""
        };
        line(format!(
            "  write         {}{private}",
            self.download_command(&sel).render()
        ));
        if self.request.run {
            line(format!(
                "  run           {} (reads the image back, no second write; resets; the defmt log until stopped)",
                probe::run_command(&t.probe_chip(), &sel, &t.elf, t.behind_bootloader()).render()
            ));
            line("  interrupt     during the write as `flash`'s: the first Ctrl-C is held until the write ends, then nothing more is done (the board is NOT reset); a second stops the write".into());
            line("                during the run: Ctrl-C is passed on to probe-rs as SIGINT and ends the run normally (exit 0); a second stops it at once".into());
        } else {
            line(format!(
                "  reset         {}",
                self.reset_command(&sel).render()
            ));
            line(format!(
                "  verify        the device answers under id `{}` within {} s (on the same USB path when known), Identify, build hash {:#018x}",
                self.new_id
                    .clone()
                    .unwrap_or_else(|| "<the id it answered with before>".into()),
                self.timeouts.come_back.as_secs(),
                t.build_hash
            ));
        }
        line("  nothing is touched by --dry-run".into());
        s
    }
}

impl FlashPlan {
    fn describe_katapult(&self) -> String {
        let t = &self.target;
        let mut s = String::new();
        let mut line = |l: String| {
            s.push_str(&l);
            s.push('\n');
        };
        line(format!("flash plan for {}:", self.name()));
        line(format!("  method        katapult ({})", self.why));
        line(format!(
            "  image         {} (build hash {:#018x}) as raw bytes from {:#010x} (must start there and end before {:#010x})",
            t.elf.display(),
            t.build_hash,
            t.app_start,
            t.flash_end
        ));
        match &self.finding {
            Finding::ById { id, previous } => line(format!(
                "  find          Kiseki USB device `{id}` in /dev/serial/by-id{}",
                previous
                    .as_ref()
                    .map(|p| format!(", else under its previous id `{p}`"))
                    .unwrap_or_default()
            )),
            Finding::Port(p) => line(format!(
                "  find          {p}: a Katapult device there (USB id {}:{}) is written directly; else the Kiseki device on it",
                usb::KATAPULT_USB_ID.0,
                usb::KATAPULT_USB_ID.1
            )),
            // CAN plans are described by canflow.
            Finding::Can { .. } | Finding::KatapultUuid { .. } | Finding::ProbeOnly { .. } => {}
        }
        let locks: Vec<String> = flow::identity_claims(self)
            .iter()
            .map(|c| match c {
                kiseki_link::owner::Claim::UsbId(i) => format!("`{i}`"),
                c => format!("{c:?}"),
            })
            .collect();
        line(format!(
            "  lock          {} for the whole run, and Katapult's serial node while open",
            if locks.is_empty() {
                "the serial device".to_string()
            } else {
                format!("device id {}", locks.join(" and "))
            }
        ));
        line(firmware_change_line(&self.request));
        line("  check         Identify; on a matching schema (reads only): motors' enable and stream state".into());
        line("                moving: refused".into());
        let fr = if self.request.force_release {
            "proceed after the warning (--force-release)"
        } else {
            "refused (--force-release proceeds after the warning)"
        };
        line(format!("                driver enabled: {fr}"));
        line(format!(
            "                state unknown: {}",
            if self.request.accept_unknown_state {
                "proceed after the warning (--accept-unknown-state)"
            } else {
                "asks on a terminal, else refused (--accept-unknown-state)"
            }
        ));
        line(
            "                the board's USB port path (sysfs) must be known, else refused".into(),
        );
        line("  enter         kiseki/bootloader/enter, frozen across schemas (an image that does not know it: the 1200-baud touch)".into());
        line(format!(
            "  match         exactly one Katapult device (USB id {}:{}) on the SAME USB port path within {} s; others are ignored, several refused",
            usb::KATAPULT_USB_ID.0,
            usb::KATAPULT_USB_ID.1,
            self.timeouts.bootloader.as_secs()
        ));
        line(format!(
            "  connect       CONNECT: application start must be {:#010x}, MCU must name {}, block size a multiple of 4 up to {}; else COMPLETE (old image starts) and refused",
            t.app_start,
            t.chip,
            katflow::MAX_BLOCK
        ));
        line("  write         SEND_BLOCK per block (Katapult erases each page just before writing it), EOF".into());
        line(
            "  verify        REQUEST_BLOCK of every block, compared with the image; then COMPLETE"
                .into(),
        );
        line(format!(
            "  come back     the device answers under id `{}` within {} s on the same USB path, Identify, build hash {:#018x}",
            self.new_id
                .clone()
                .unwrap_or_else(|| "<the id it answered with before>".into()),
            self.timeouts.come_back.as_secs(),
            t.build_hash
        ));
        line("  interrupt     Ctrl-C/SIGTERM/SIGHUP stop between blocks; the board is left waiting in Katapult (partial image: flash again)".into());
        line("  nothing is touched by --dry-run".into());
        s
    }
}

/// The end of the flash probe-rs knows for the STM32H750 (its target
/// description has the datasheet's 128 KiB; the board file treats the part
/// as 1 MiB, fw/README.md "STM32H750").
const H750_PROBE_RS_FLASH_END: u32 = 0x0802_0000;

/// An STM32H750 target: probe-rs knows less flash than the board uses.
pub(crate) fn probe_rs_map_limited(target: &Target) -> bool {
    target.chip.to_ascii_uppercase().starts_with("STM32H750")
}

/// Why probe-rs cannot write this image: an STM32H750 image linked past the
/// flash probe-rs knows for the part (K-646). `run`: for `debug-run`.
fn beyond_probe_rs_map(target: &Target, run: bool) -> Option<String> {
    if !probe_rs_map_limited(target) || target.app_start < H750_PROBE_RS_FLASH_END {
        return None;
    }
    let (what, help) = probe_rs_refusal_words(run);
    Some(format!(
        "{what} on the {}: the image starts at {:#010x}, outside the flash map probe-rs has for the part \
         (0x08000000..{H750_PROBE_RS_FLASH_END:#010x}); {help} (fw/README.md, STM32H750)",
        target.chip, target.app_start
    ))
}

/// Why probe-rs cannot write this image of `len` bytes from the
/// application start: an STM32H750 image that starts inside the flash
/// probe-rs knows but ends past it (`bootloader "none"` puts it at
/// 0x08000000; quickfix review finding 5). Checked once the image's bytes
/// are read, before anything is touched.
pub(crate) fn ends_beyond_probe_rs_map(target: &Target, len: usize, run: bool) -> Option<String> {
    let end = u64::from(target.app_start) + len as u64;
    if !probe_rs_map_limited(target) || end <= u64::from(H750_PROBE_RS_FLASH_END) {
        return None;
    }
    let (what, help) = probe_rs_refusal_words(run);
    Some(format!(
        "{what} on the {}: the image ends at {end:#010x}, past the flash map probe-rs has for the part \
         (0x08000000..{H750_PROBE_RS_FLASH_END:#010x}); {help} (fw/README.md, STM32H750)",
        target.chip
    ))
}

fn probe_rs_refusal_words(run: bool) -> (&'static str, &'static str) {
    if run {
        (
            "`debug-run`",
            "flash it with Katapult and read the log with `probe-rs attach`",
        )
    } else {
        (
            "probe-rs",
            "flash it with Katapult (--flash-method katapult)",
        )
    }
}

/// Resolve what the user asked for: method, finding, refusals that need no
/// board (proposal sections 3 and 5). Pure.
pub fn plan(target: Target, request: Request) -> Result<FlashPlan, Failure> {
    if request.run {
        if request.method.is_some_and(|m| m != Method::ProbeRs) {
            return Err(Failure::refused(
                "`debug-run` flashes and runs through a debug probe (probe-rs) only, by no other method",
            ));
        }
        if request.usb_path.is_some()
            || request.uf2_dir.is_some()
            || request.katapult_uuid.is_some()
            || request.can_interface.is_some()
        {
            return Err(Failure::refused(
                "--usb-path, --uf2-dir, --katapult-uuid and --can-interface belong to other flash methods, not to `debug-run` (probe-rs)",
            ));
        }
    }
    let over = if request.run {
        Some(Method::ProbeRs)
    } else {
        request.method
    };
    let (method, mut method_why) = choose_method(&target, over)?;
    if request.run && request.method.is_none() {
        method_why = "`debug-run`: through a debug probe".into();
    }
    if method == Method::ProbeRs
        && kiseki_board::build_target::probe_rs_chip(&target.chip).is_none()
    {
        return Err(Failure::refused(
            Message::error(format!(
                "{}: no probe-rs target is known for the {} (only the 512 KiB GD32F425 parts are driven as the STM32F407VE)",
                target.device.as_deref().unwrap_or(&target.board),
                target.chip
            ))
            .help("flash it with Katapult, or by hand (fw/README.md)"),
        ));
    }
    if method == Method::ProbeRs
        && let Some(e) = beyond_probe_rs_map(&target, request.run)
    {
        return Err(Failure::refused(e));
    }
    let built = match method {
        Method::ProbeRs => true,
        Method::Katapult => true,
        Method::Rp2040Rom => target.link == LinkClass::Usb && target.rp2040,
    };
    if !built {
        return Err(Failure::refused(not_built(method, &target)));
    }
    if (request.katapult_uuid.is_some() || request.can_interface.is_some())
        && !(method == Method::Katapult && target.link == LinkClass::Can)
    {
        return Err(Failure::refused(
            "--katapult-uuid and --can-interface are for the katapult method on a CAN link",
        ));
    }
    if method == Method::Katapult && target.link == LinkClass::Can {
        return canflow::plan(target, request, method, method_why);
    }
    if method == Method::Katapult && target.link == LinkClass::Uart {
        return uartflow::plan(target, request, method, method_why);
    }
    if method == Method::Katapult && request.dead_board {
        return Err(Failure::refused(
            "--dead-board is for the probe-rs method: Katapult is reached through the running image; \
             a board that runs other firmware (reset by the 1200-baud touch) or already waits in Katapult \
             (double reset, button, empty application) is named by its node with --port",
        ));
    }
    if method == Method::Katapult && request.probe.is_some() {
        return Err(Failure::refused(
            "--probe names a debug probe, which the katapult method does not use (--flash-method probe-rs)",
        ));
    }
    if method == Method::Rp2040Rom && (request.dead_board || request.probe.is_some()) {
        return Err(Failure::refused(
            "--dead-board and --probe are for the probe-rs method: an RP2040 that runs no Kiseki image is flashed from its ROM \
             bootloader (hold BOOT while plugging it in, then name it with --usb-path)",
        ));
    }
    if method != Method::Rp2040Rom && (request.usb_path.is_some() || request.uf2_dir.is_some()) {
        return Err(Failure::refused(
            "--usb-path and --uf2-dir are for the rp2040-rom method (an RP2040 in its ROM bootloader)",
        ));
    }
    if request.usb_path.is_some() && request.port.is_some() {
        return Err(Failure::refused(
            "--usb-path names a board already in its ROM bootloader, --port a running one: give one of them",
        ));
    }
    if request.run {
        // `debug-run` has no come-back check, so it needs no id to wait for. Where
        // the board cannot be reached on its link, only the probe-only
        // path is left: --dead-board's (state and identity unknown).
        let name = target
            .device
            .as_deref()
            .unwrap_or(&target.board)
            .to_string();
        let link_name = match target.link {
            LinkClass::Can => "CAN",
            LinkClass::Uart => "UART",
            LinkClass::Usb => "USB",
        };
        let unreachable = match target.link {
            LinkClass::Can | LinkClass::Uart => {
                if request.port.is_some() {
                    return Err(Failure::refused(format!(
                        "{name}: --port names a USB serial device; this board's link is {link_name}"
                    )));
                }
                Some((
                    format!("`debug-run` does not look for a device on a {link_name} link"),
                    "with the debug probe wired to it, add --dead-board",
                ))
            }
            LinkClass::Usb
                if request.port.is_none()
                    && target.config_path.is_none()
                    && target.id.is_none() =>
            {
                Some((
                    "the image has no device id and no --port names its serial device".to_string(),
                    "name the board's serial device with --port TTY (its state is then read), \
                     or, with the debug probe wired to it, add --dead-board",
                ))
            }
            LinkClass::Usb => None,
        };
        if let Some((why, fix)) = unreachable {
            if !request.dead_board {
                return Err(Failure::refused(
                    Message::error(format!(
                        "{name}: {why}, so its state and identity cannot be checked"
                    ))
                    .help(format!(
                        "{fix} (state and identity unknown: a terminal confirmation, or, after supporting the axes, \
                         --accept-unknown-state with --probe VID:PID:SERIAL --yes)"
                    )),
                ));
            }
            let new_id = target.id.clone();
            return Ok(FlashPlan {
                target,
                request,
                method,
                why: method_why,
                finding: Finding::ProbeOnly { why },
                new_id,
                timeouts: Timeouts::default(),
                image_id: None,
            });
        }
    }
    if target.link != LinkClass::Usb {
        return Err(Failure::refused(
            Message::error(format!(
                "{}: finding a device on a {} link is not built yet",
                target.device.as_deref().unwrap_or(&target.board),
                match target.link {
                    LinkClass::Can => "CAN",
                    _ => "UART",
                }
            ))
            .help(if method == Method::ProbeRs {
                "`flash` by probe has no come-back check over this link yet: \
                 `debug-run --dead-board` writes and runs it through the probe, \
                 or flash with Katapult (fw/README.md)"
            } else {
                "flash it by probe with the board on USB, or by hand (fw/README.md)"
            }),
        ));
    }
    let finding = match (&request.port, &target.config_path, &target.id) {
        (Some(p), _, _) => Finding::Port(p.clone()),
        (None, Some(p), _) => Finding::Port(p.clone()),
        (None, None, Some(id)) => Finding::ById {
            id: id.clone(),
            previous: target.previous_id.clone(),
        },
        (None, None, None) => {
            return Err(Failure::refused(
                Message::error(format!(
                    "{}: the image has no device id",
                    target.device.as_deref().unwrap_or(&target.board)
                ))
                .help("name the board's serial device with --port TTY"),
            ));
        }
    };
    let new_id = target.id.clone();
    let mut timeouts = Timeouts::default();
    if method == Method::Rp2040Rom {
        // proposal 4.4: 15 s for the RP2040 (PROPOSED)
        timeouts.come_back = Duration::from_secs(15);
    }
    Ok(FlashPlan {
        target,
        request,
        method,
        why: method_why,
        finding,
        new_id,
        timeouts,
        image_id: None,
    })
}

/// An RP2040 on a CAN link: its ROM bootloader has USB only, and the image
/// that comes back is on a bus this program does not look at yet.
fn rp2040_can(t: &Target) -> Failure {
    Failure::refused(
        Message::error(format!(
            "{}: an RP2040 is not flashed over CAN",
            t.device.as_deref().unwrap_or(&t.board)
        ))
        .help(
            "build the image (`cargo fw build`), hold BOOT while plugging the board into USB, and copy the .uf2 file \
             to the drive that appears (docs/user/05-flashing.md)",
        ),
    )
}

/// The method for this board and link (proposal section 3), or the user's.
pub fn choose_method(t: &Target, over: Option<Method>) -> Result<(Method, String), Failure> {
    let bl = t.bootloader.as_str();
    let no_can = t.rp2040 && t.link == LinkClass::Can;
    if no_can && over.is_none_or(|m| m == Method::Rp2040Rom) {
        return Err(rp2040_can(t));
    }
    if let Some(m) = over {
        if m == Method::Katapult && bl == "none" {
            return Err(Failure::refused(
                Message::error(format!(
                    "--flash-method katapult: board {} is built with `bootloader \"none\"`, so the image is linked at the start of flash, where Katapult lives",
                    t.board
                ))
                .help("build it for Katapult (the device's `bootloader` child), or use --flash-method probe-rs"),
            ));
        }
        return Ok((m, "--flash-method".into()));
    }
    let auto = match (bl, t.link) {
        ("katapult", LinkClass::Usb) => (Method::Katapult, "bootloader katapult, USB link"),
        ("katapult", LinkClass::Can) => (Method::Katapult, "bootloader katapult, CAN link"),
        ("katapult", LinkClass::Uart) => (Method::Katapult, "bootloader katapult, UART link"),
        ("none", LinkClass::Usb) if t.rp2040 => {
            (Method::Rp2040Rom, "bootloader none, RP2040 on USB")
        }
        ("none", _) if !t.rp2040 => (
            Method::ProbeRs,
            "bootloader none on an STM32: only a debug probe writes at the start of flash",
        ),
        ("sd-card", _) => {
            return Err(Failure::refused(
                Message::error(format!("board {} is built for its SD-card bootloader", t.board))
                    .help("copy the image to the SD card as firmware.bin and power cycle, or use --flash-method probe-rs"),
            ));
        }
        (other, _) => {
            return Err(Failure::refused(
                Message::error(format!(
                    "board {}: no flash method for bootloader `{other}` on this link",
                    t.board
                ))
                .help("--flash-method probe-rs with a debug probe"),
            ));
        }
    };
    Ok((auto.0, auto.1.to_string()))
}

fn not_built(m: Method, t: &Target) -> Message {
    Message::error(format!(
        "flash method {} for {} is not built yet",
        m.name(),
        t.device.as_deref().unwrap_or(&t.board)
    ))
    .help("with a debug probe wired to this board, --flash-method probe-rs; otherwise flash by hand (docs/user/05-flashing.md)")
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_can;
#[cfg(test)]
mod tests_katapult;
#[cfg(test)]
mod tests_rp2040;
#[cfg(test)]
mod tests_uart;
