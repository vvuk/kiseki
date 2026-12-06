// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The firmware flash step (`docs/firmware-flash-proposal.md`, slice 1).
//!
//! One library that `cargo build-fw --flash` calls (and later the daemon): no command-line parsing here. The caller describes the
//! image and the device ([`Target`]) and what the user asked for
//! ([`Request`]); [`plan`] resolves that to a [`FlashPlan`] (a pure
//! function: the method, how the board will be found, what is checked, the
//! exact external commands), which [`FlashPlan::describe`] prints for
//! `--print`; [`flash`] runs it against an [`Env`] (the system's, or a fake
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

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

mod canflow;
mod confirm;
pub mod env;
mod flow;
pub mod image;
pub mod katapult;
mod katflow;
pub mod picoboot;
mod private;
pub mod probe;
mod rpflow;
pub mod usb;

pub use env::{BoardState, Env, ExtCommand, Session, SystemEnv};
pub use flow::flash;
pub use katflow::{check_connect, mcu_matches};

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

/// Why a flash run did not succeed: the exit kind and the text for the user
/// (what happened, the board's likely state, how to recover).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// Exit kind.
    pub kind: ExitKind,
    /// The message.
    pub message: String,
}

impl Failure {
    pub(crate) fn refused(m: impl Into<String>) -> Self {
        Failure {
            kind: ExitKind::Refused,
            message: m.into(),
        }
    }
    pub(crate) fn failed(m: impl Into<String>) -> Self {
        Failure {
            kind: ExitKind::Failed,
            message: m.into(),
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// A flash method (`--flash-method`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// A debug probe through the `probe-rs` program.
    ProbeRs,
    /// Katapult over the USB serial device or CAN (slices 2 and 4).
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
    /// The image was not built by this run (`cargo build-fw --flash --elf`):
    /// [`flash`] first reads its build identity and checks it against
    /// `build_hash` ([`check_prebuilt`]), before anything is touched.
    pub prebuilt: bool,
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
}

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
    Err(Failure::refused(format!(
        "wrong board for {who}: its chip ({source}) gives the chip suffix `{got}`, so the image (prefix `{prefix}`, \
         id-suffix=\"chip\") would come back as `{prefix}-{got}`, not `{id}`. Nothing was touched. Flash the board whose \
         Katapult CAN UUID starts with {want}, or, if this is the board you mean, name it `id=\"{prefix}-{got}\"` in the config"
    )))
}

/// The `--print` line of a chip-suffixed target: how the id it comes back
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

/// The checks of a prebuilt image before anything is touched: the build
/// identity in its bytes (its [`image::BUILD_HASH_SYMBOL`] static, read from
/// the flat image from its lowest load address at the static's load address,
/// [`image::build_hash`]) must be the build hash this config and device
/// resolve to, and the image must start at the application start (so that
/// flat image is the one written) and fit the flash. `Ok` is the ELF's hash.
pub fn check_prebuilt(t: &Target, elf: &[u8]) -> Result<u64, Failure> {
    let path = t.elf.display();
    let who = match &t.device {
        Some(d) => format!("device `{d}` (board {})", t.board),
        None => format!("board {}", t.board),
    };
    let hash = image::build_hash(elf).map_err(|e| {
        Failure::refused(format!(
            "{path} carries no build identity: {e}. Only an image built by `cargo build-fw` \
             with the build-identity static can be flashed with --elf; rebuild it. \
             Nothing was sent to the board."
        ))
    })?;
    if hash != t.build_hash {
        return Err(Failure::refused(format!(
            "{path} was built with build hash {hash:#018x}, but {who} resolves to build hash \
             {:#018x} from this config: it is the image of another device, board or link, or \
             was built from a different config or options. Build it for {who} from the same \
             config (and flags) and copy that ELF. Nothing was sent to the board.",
            t.build_hash
        )));
    }
    image::flat_binary(elf, t.app_start, t.flash_end)
        .map_err(|e| Failure::refused(format!("{path}: {e}. Nothing was sent to the board.")))?;
    Ok(hash)
}

/// The resolved flash step: what [`flash`] will do. Printed by `--print`.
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
        probe::download_command(&self.target.chip, probe, &self.target.elf)
    }

    /// The `probe-rs reset` command through `probe`.
    pub fn reset_command(&self, probe: &str) -> ExtCommand {
        probe::reset_command(&self.target.chip, probe)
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

    /// The plan as text (`--print`): method, finding, checks, commands.
    pub fn describe(&self) -> String {
        let mut s = self.describe_method();
        if let Some(l) = chip_suffix_line(&self.target, self.request.katapult_uuid.as_ref()) {
            // Before the closing "nothing is touched" line, where there is one.
            let at = s.rfind("  nothing is touched").unwrap_or(s.len());
            s.insert_str(at, &format!("{l}\n"));
        }
        s
    }

    fn describe_method(&self) -> String {
        if self.method == Method::Katapult && self.target.link == LinkClass::Can {
            return canflow::describe(self);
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
            // Never planned for probe-rs.
            Finding::Can { .. } | Finding::KatapultUuid { .. } => {}
        }
        if self.request.dead_board {
            line(
                "                --dead-board: if it does not answer, flash it anyway (state unknown)"
                    .into(),
            );
        }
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
        line("  check         Identify; on a matching schema (reads only, none restarts the board's host-loss timer):".into());
        line("                every motor's enable and stream state, the heaters' duty/armed state, the chip UID's hash".into());
        line("                moving: refused; a heater on: refused (the probe halts the MCU with its outputs frozen)".into());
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
            t.chip
        ));
        match self.uid_address() {
            Some(a) => line(format!(
                "  identity      {}: the UID through the probe must equal the one the board reported; a mismatch refuses",
                probe::read_uid_command(&t.chip, &sel, a).render()
            )),
            None => line(format!(
                "  identity      {} has no memory-mapped UID: not checked; a confirmation naming probe and chip is required",
                t.chip
            )),
        }
        line("                (not checked: the confirmation is required; --yes answers it only with --probe)".into());
        line(format!(
            "  write         {}{}",
            self.download_command(&sel).render(),
            if t.prebuilt {
                " (run on a private copy of the bytes checked at the start, not on this path)"
            } else {
                ""
            }
        ));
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
        line("  nothing is touched by --print".into());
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
            Finding::Can { .. } | Finding::KatapultUuid { .. } => {}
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
        line("  check         Identify; on a matching schema (reads only): motors' enable and stream state, heaters".into());
        line("                moving: refused".into());
        let fr = if self.request.force_release {
            "proceed after the warning (--force-release)"
        } else {
            "refused (--force-release proceeds after the warning)"
        };
        line(format!("                driver enabled or heater on: {fr}"));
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
        line("  enter         kiseki/bootloader/enter (an image on another schema: the 1200-baud touch)".into());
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
        line("  nothing is touched by --print".into());
        s
    }
}

/// Resolve what the user asked for: method, finding, refusals that need no
/// board (proposal sections 3 and 5). Pure.
pub fn plan(target: Target, request: Request) -> Result<FlashPlan, Failure> {
    let (method, why) = choose_method(&target, request.method)?;
    let built = match method {
        Method::ProbeRs => true,
        Method::Katapult => matches!(target.link, LinkClass::Usb | LinkClass::Can),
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
        return canflow::plan(target, request, method, why);
    }
    if method == Method::Katapult && request.dead_board {
        return Err(Failure::refused(
            "--dead-board is for the probe-rs method: Katapult is reached through the running image, \
             or, for a board already waiting in Katapult (double reset, button, empty application), by naming its node with --port",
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
    if target.link != LinkClass::Usb {
        return Err(Failure::refused(format!(
            "{}: finding a device on a {} link is not built yet (flash slice 1 finds USB devices only; CAN is slice 4). \
             Flash it by probe with the board on USB, or by hand (fw/README.md)",
            target.device.as_deref().unwrap_or(&target.board),
            match target.link {
                LinkClass::Can => "CAN",
                _ => "UART",
            }
        )));
    }
    let finding = match (&request.port, &target.config_path, &target.id) {
        (Some(p), _, _) => Finding::Port(p.clone()),
        (None, Some(p), _) => Finding::Port(p.clone()),
        (None, None, Some(id)) => Finding::ById {
            id: id.clone(),
            previous: target.previous_id.clone(),
        },
        (None, None, None) => {
            return Err(Failure::refused(format!(
                "{}: the image has no device id (a board-mode build or a config without `link id=`): \
                 name the board's serial device with --port TTY",
                target.device.as_deref().unwrap_or(&target.board)
            )));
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
        why,
        finding,
        new_id,
        timeouts,
    })
}

/// The method for this board and link (proposal section 3), or the user's.
pub fn choose_method(t: &Target, over: Option<Method>) -> Result<(Method, String), Failure> {
    let bl = t.bootloader.as_str();
    if let Some(m) = over {
        if m == Method::Katapult && bl == "none" {
            return Err(Failure::refused(format!(
                "--flash-method katapult: board {} is built with `bootloader \"none\"`: the image is linked at the start of flash, \
                 where Katapult lives; build it for Katapult (the device's `bootloader` child) or use --flash-method probe-rs",
                t.board
            )));
        }
        return Ok((m, "--flash-method".into()));
    }
    let auto = match (bl, t.link) {
        ("katapult", LinkClass::Usb) => (Method::Katapult, "bootloader katapult, USB link"),
        ("katapult", LinkClass::Can) => (Method::Katapult, "bootloader katapult, CAN link"),
        ("katapult", LinkClass::Uart) => {
            return Err(Failure::refused(format!(
                "board {}: Katapult on a UART link is not supported; use --flash-method probe-rs with a debug probe on this board",
                t.board
            )));
        }
        ("none", LinkClass::Usb) if t.rp2040 => {
            (Method::Rp2040Rom, "bootloader none, RP2040 on USB")
        }
        ("none", _) if !t.rp2040 => (
            Method::ProbeRs,
            "bootloader none on an STM32: only a debug probe writes at the start of flash",
        ),
        ("sd-card", _) => {
            return Err(Failure::refused(format!(
                "board {} is built for its SD-card bootloader: copy the image to the SD card as firmware.bin and power cycle \
                 (or --flash-method probe-rs with a debug probe on this board)",
                t.board
            )));
        }
        (other, _) => {
            return Err(Failure::refused(format!(
                "board {}: no flash method for bootloader `{other}` on this link; --flash-method probe-rs with a debug probe",
                t.board
            )));
        }
    };
    Ok((auto.0, auto.1.to_string()))
}

fn not_built(m: Method, t: &Target) -> String {
    let slice = match (m, t.link) {
        (Method::Katapult, LinkClass::Can) => "slice 4",
        (Method::Katapult, _) => "slice 2",
        (Method::Rp2040Rom, _) => "slice 3",
        (Method::ProbeRs, _) => "slice 1",
    };
    format!(
        "flash method {} for {} is not built yet ({slice} of docs/firmware-flash-proposal.md). \
         With a debug probe wired to this board: --flash-method probe-rs; otherwise flash by hand (docs/user/05-flashing.md)",
        m.name(),
        t.device.as_deref().unwrap_or(&t.board)
    )
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_can;
#[cfg(test)]
mod tests_katapult;
#[cfg(test)]
mod tests_rp2040;
