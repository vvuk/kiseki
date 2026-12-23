// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The firmware backup (`ks-fw backup`): a board's application area read
//! through Katapult into a pair of files, `NAME.bin` (the raw bytes from
//! the application start, trimmed of trailing all-0xFF blocks) and
//! `NAME.backup.kdl` (what was read, from which board, how it ran).
//!
//! The board is selected and entered into Katapult by the flash paths
//! (`flow.rs`, `katflow.rs`, `canflow.rs`, `uartflow.rs`) with
//! [`crate::Request::backup`] set: after CONNECT and its checks, the session
//! reads every block of `[application start, Mcu::window_end_kib)` with
//! REQUEST_BLOCK ([`client::read_window`]), writes the pair, sends COMPLETE,
//! and the come-back check sees the board run what it ran. Nothing is ever
//! written to the board. What bounds a
//! read: `docs/katapult-interface.md` "REQUEST_BLOCK addresses".

use crate::env::Env;
use crate::katapult::assumed::{Assumption, MCU_FAMILY_CHARS};
use crate::katapult::client::{self, Client, KError, Port, ReadStop};
use crate::katapult::proto::ConnectInfo;
use crate::{ExitKind, Failure, FlashPlan, Method, NOTHING_WRITTEN};
use kiseki_kdl::kdl::KdlNode;
use kiseki_term::Message;
use std::io::Write as _;
use std::path::{Path, PathBuf};

/// What `ks-fw backup` was asked for (the board selection is the flash
/// request's).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupSpec {
    /// `--out NAME.bin`: the raw file; the record goes beside it as
    /// `NAME.backup.kdl`.
    pub out: PathBuf,
    /// When the backup was taken (UTC, `YYYY-MM-DDTHH:MM:SSZ`), for the
    /// record.
    pub taken: String,
    /// The tool that took it (`ks-fw <version>`), for the record.
    pub tool: String,
    /// The printer config's file name, when one named the device.
    pub config: Option<String>,
    /// Set by the check before the board is touched when files were there
    /// and the user agreed to replace them (`--yes` or a terminal's yes):
    /// only then may the read's files take the place of a file; otherwise
    /// a file that appeared meanwhile is kept.
    pub overwrite_approved: std::cell::Cell<bool>,
}

/// The automatic backup of `ks-fw flash`: where the pair goes and what the
/// record says of the run. The files are
/// `<dir>/<device>-<YYYYMMDDTHHMMSSZ>.bin` and `.backup.kdl`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoBackup {
    /// The directory (created when missing).
    pub dir: PathBuf,
    /// When the run started (UTC, `YYYY-MM-DDTHH:MM:SSZ`): the record's
    /// `taken` and, without `-` and `:`, the files' time stamp.
    pub taken: String,
    /// The tool (`ks-fw <version>`), for the record.
    pub tool: String,
    /// The printer config's file name, when one named the device.
    pub config: Option<String>,
}

/// The suffix of the record beside `NAME.bin`.
pub const RECORD_SUFFIX: &str = ".backup.kdl";

/// The files of one backup: the pair, and the pair a read that ended early
/// writes instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Files {
    /// `NAME.bin`.
    pub bin: PathBuf,
    /// `NAME.backup.kdl`.
    pub record: PathBuf,
    /// `NAME.partial.bin`.
    pub partial_bin: PathBuf,
    /// `NAME.partial.backup.kdl`.
    pub partial_record: PathBuf,
}

impl Files {
    /// The files for `--out` (`NAME.bin`); refused unless it ends in `.bin`
    /// with a name before it.
    pub fn of(out: &Path) -> Result<Files, String> {
        let file = out.file_name().and_then(|f| f.to_str()).unwrap_or("");
        let Some(stem) = file.strip_suffix(".bin").filter(|s| !s.is_empty()) else {
            return Err(format!(
                "--out {}: the backup's raw file must be named NAME.bin (it is written as NAME.bin and NAME{RECORD_SUFFIX})",
                out.display()
            ));
        };
        let at = |name: String| out.with_file_name(name);
        Ok(Files {
            bin: out.to_path_buf(),
            record: at(format!("{stem}{RECORD_SUFFIX}")),
            partial_bin: at(format!("{stem}.partial.bin")),
            partial_record: at(format!("{stem}.partial{RECORD_SUFFIX}")),
        })
    }

    fn all(&self) -> [&Path; 4] {
        [
            &self.bin,
            &self.record,
            &self.partial_bin,
            &self.partial_record,
        ]
    }
}

/// How the board answered before it was entered into Katapult (the
/// record's `ran`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ran {
    /// A Kiseki image: its id, build hash and image id.
    Kiseki {
        /// The device id it answered with.
        device_id: String,
        /// Its build hash.
        build_hash: u64,
        /// Its image id (`none` for an image without one).
        image_id: kiseki_proto::ImageId,
    },
    /// Klipper, on evidence (a CAN node answering the Katapult query as
    /// another firmware, or a serial port whose `identify` dictionary says
    /// `app` Klipper).
    Klipper {
        /// What showed it.
        evidence: String,
        /// The dictionary's `version`, when `identify` was read.
        version: Option<String>,
        /// The dictionary's `config.MCU`, when `identify` was read.
        mcu: Option<String>,
    },
    /// Not Kiseki, and nothing says what.
    Other {
        /// What showed it.
        evidence: String,
    },
    /// Not known: the board already waited in Katapult.
    Unknown {
        /// Why it is not known.
        evidence: String,
    },
}

impl Ran {
    fn word(&self) -> &'static str {
        match self {
            Ran::Kiseki { .. } => "kiseki",
            Ran::Klipper { .. } => "klipper",
            Ran::Other { .. } => "other",
            Ran::Unknown { .. } => "unknown",
        }
    }
}

/// The link the board was read over (the record's `link`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkRec {
    /// USB: the board's USB port path and, when sysfs showed them, the
    /// `VID:PID` and serial number of the device it was before the entry,
    /// and the serial number of its Katapult device.
    Usb {
        /// USB port path (`1-1.3`), when known.
        usb_path: Option<String>,
        /// `VID:PID` of the running firmware's device, when known.
        usb_id: Option<String>,
        /// The running firmware's USB serial number, when known.
        serial: Option<String>,
        /// Katapult's USB serial number, when known.
        katapult_serial: Option<String>,
    },
    /// CAN: the interface and Katapult's UUID (wire order, hex).
    Can {
        /// Interface.
        interface: String,
        /// Katapult's CAN UUID, 12 hex digits.
        katapult_uuid: String,
    },
    /// A UART: the port and Katapult's rate.
    Uart {
        /// The serial port.
        path: String,
        /// Katapult's baud rate.
        baud: u32,
    },
}

/// What the entry path knew of the board when it reached Katapult.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Origin {
    pub(crate) ran: Ran,
    pub(crate) link: LinkRec,
    /// The chip id's hash (`kiseki/describe` `uid_hash`), when the board ran
    /// Kiseki and reported it.
    pub(crate) uid_hash: Option<u64>,
}

/// The record `NAME.backup.kdl` holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupRecord {
    /// When it was taken (UTC).
    pub taken: String,
    /// The tool that took it.
    pub tool: String,
    /// The config's device name, when one named it.
    pub device: Option<String>,
    /// The config file's name, when one named the device.
    pub config: Option<String>,
    /// The board id (board file stem).
    pub board: String,
    /// The board file's chip.
    pub chip: String,
    /// The chip's family (`stm32g0b1`), the part Katapult's MCU string must
    /// name.
    pub family: String,
    /// What CONNECT reported.
    pub katapult: ConnectInfo,
    /// The link.
    pub link: LinkRec,
    /// The chip id's hash, when the board ran Kiseki and reported it.
    pub uid_hash: Option<u64>,
    /// What ran.
    pub ran: Ran,
    /// The bytes: their length (a whole number of blocks, at least one
    /// block for a complete read), sha256 (lower-case hex) and the window's
    /// end (absolute, exclusive).
    pub length: u64,
    /// sha256 of the `.bin` file, lower-case hex.
    pub sha256: String,
    /// The end of the window read (absolute, exclusive).
    pub window_end: u32,
    /// A read that ended early: the address of the first block not read,
    /// and why. A pair with it is a partial one, written under
    /// `NAME.partial.*`; restore refuses it.
    pub stopped: Option<(u32, String)>,
}

/// The chip family as the record names it: the start of the chip name that
/// Katapult's MCU string must contain (`katflow::mcu_matches`).
pub fn family_of(chip: &str) -> String {
    chip.to_ascii_lowercase()
        .chars()
        .take(MCU_FAMILY_CHARS)
        .collect()
}

/// `data` without its trailing all-0xFF blocks of `block` bytes; at least
/// one block is kept (and nothing of an empty `data`).
pub fn trimmed(data: &[u8], block: usize) -> &[u8] {
    if block == 0 {
        return data;
    }
    let mut n = data.len() / block;
    while n > 1 && data[(n - 1) * block..n * block].iter().all(|&b| b == 0xFF) {
        n -= 1;
    }
    &data[..n * block]
}

/// sha256 of `data`, lower-case hex.
pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A KDL string literal.
fn q(s: &str) -> String {
    kiseki_kdl::edit::quote(s)
}

impl BackupRecord {
    /// The record as KDL text (read back by [`BackupRecord::parse`]).
    pub fn to_kdl(&self) -> String {
        let mut s = String::from("firmware-backup version=1 {\n");
        let mut line = |l: String| {
            s.push_str("    ");
            s.push_str(&l);
            s.push('\n');
        };
        line(format!("taken {} tool={}", q(&self.taken), q(&self.tool)));
        line(format!("board {}", q(&self.board)));
        if let Some(d) = &self.device {
            line(format!(
                "device {}{}",
                q(d),
                self.config
                    .as_ref()
                    .map(|c| format!(" config={}", q(c)))
                    .unwrap_or_default()
            ));
        }
        line(format!("chip {} family={}", q(&self.chip), q(&self.family)));
        let k = &self.katapult;
        line(format!(
            "katapult mcu={} version={} protocol={:#010x} app-start={:#010x} block-size={}",
            q(&k.mcu),
            q(&k.version),
            k.protocol,
            k.app_start,
            k.block_size
        ));
        line(match &self.link {
            LinkRec::Usb {
                usb_path,
                usb_id,
                serial,
                katapult_serial,
            } => {
                let prop = |k: &str, v: &Option<String>| {
                    v.as_ref()
                        .map(|v| format!(" {k}={}", q(v)))
                        .unwrap_or_default()
                };
                format!(
                    "link \"usb\"{}{}{}{}",
                    prop("usb-path", usb_path),
                    prop("usb-id", usb_id),
                    prop("serial", serial),
                    prop("katapult-serial", katapult_serial)
                )
            }
            LinkRec::Can {
                interface,
                katapult_uuid,
            } => format!(
                "link \"can\" interface={} katapult-uuid={}",
                q(interface),
                q(katapult_uuid)
            ),
            LinkRec::Uart { path, baud } => {
                format!("link \"uart\" path={} baud={baud}", q(path))
            }
        });
        if let Some(h) = self.uid_hash {
            line(format!("uid-hash {h:#018x}"));
        }
        line(match &self.ran {
            Ran::Kiseki {
                device_id,
                build_hash,
                image_id,
            } => format!(
                "ran \"kiseki\" device-id={} build-hash={build_hash:#018x} image-id={}",
                q(device_id),
                q(&image_id.to_string())
            ),
            Ran::Klipper {
                evidence,
                version,
                mcu,
            } => format!(
                "ran \"klipper\" evidence={}{}{}",
                q(evidence),
                version
                    .as_ref()
                    .map(|v| format!(" version={}", q(v)))
                    .unwrap_or_default(),
                mcu.as_ref()
                    .map(|v| format!(" mcu={}", q(v)))
                    .unwrap_or_default()
            ),
            Ran::Other { evidence } | Ran::Unknown { evidence } => {
                format!("ran {} evidence={}", q(self.ran.word()), q(evidence))
            }
        });
        line(format!(
            "data length={} sha256={} window-end={:#010x}{}",
            self.length,
            q(&self.sha256),
            self.window_end,
            self.stopped
                .as_ref()
                .map(|(a, r)| format!(" stopped-at={a:#010x} reason={}", q(r)))
                .unwrap_or_default()
        ));
        s.push_str("}\n");
        s
    }

    /// Read a record strictly: an unknown node or property, a missing one,
    /// or a value of the wrong kind is an error (every one found, with its
    /// line and column in `file`).
    pub fn parse(file: &Path, text: &str) -> Result<BackupRecord, kiseki_kdl::Error> {
        use kiseki_kdl as k;
        let mut ctx = k::Ctx::new(file, text);
        let doc = k::parse_document(&mut ctx);
        let r = doc.and_then(|d| match d.nodes() {
            [n] if n.name().value() == "firmware-backup" => read_root(&mut ctx, n),
            _ => {
                ctx.err(
                    0,
                    "a backup record holds exactly one node, `firmware-backup`",
                );
                None
            }
        });
        match r {
            Some(r) if ctx.errors.is_empty() => Ok(r),
            _ => Err(kiseki_kdl::Error(ctx.errors)),
        }
    }
}

const ROOT_CHILDREN: &str = "taken, board, device, chip, katapult, link, uid-hash, ran, data";

fn read_root(ctx: &mut kiseki_kdl::Ctx<'_>, root: &KdlNode) -> Option<BackupRecord> {
    use kiseki_kdl as k;
    k::shape(ctx, root, 0, &["version"], true);
    let v = k::req(ctx, root, "version").and_then(|e| k::v_int::<u32>(ctx, e));
    if let Some(v) = v
        && v != 1
    {
        ctx.err(
            root.span().offset(),
            format!("backup record version {v}: this tool reads version 1"),
        );
    }
    let mut seen = Vec::new();
    let mut taken = None;
    let mut board = None;
    let mut device = None;
    let mut chip = None;
    let mut katapult = None;
    let mut link = None;
    let mut uid_hash = None;
    let mut ran = None;
    let mut data = None;
    for c in k::children(root) {
        if !k::once(ctx, &mut seen, c) {
            continue;
        }
        match c.name().value() {
            "taken" => {
                k::shape(ctx, c, 1, &["tool"], false);
                taken = Some((
                    k::str_arg(ctx, c, 0, "the time")?,
                    k::req_str(ctx, c, "tool")?,
                ));
            }
            "board" => board = k::child_str(ctx, c),
            "device" => {
                k::shape(ctx, c, 1, &["config"], false);
                device = Some((
                    k::str_arg(ctx, c, 0, "the name")?,
                    k::opt_str(ctx, c, "config")?,
                ));
            }
            "chip" => {
                k::shape(ctx, c, 1, &["family"], false);
                chip = Some((
                    k::str_arg(ctx, c, 0, "the chip")?,
                    k::req_str(ctx, c, "family")?,
                ));
            }
            "katapult" => {
                k::shape(
                    ctx,
                    c,
                    0,
                    &["mcu", "version", "protocol", "app-start", "block-size"],
                    false,
                );
                let mut int = |key: &str| k::req(ctx, c, key).and_then(|e| k::v_int::<u32>(ctx, e));
                let (protocol, app_start, block_size) =
                    (int("protocol"), int("app-start"), int("block-size"));
                katapult = Some(ConnectInfo {
                    protocol: protocol?,
                    app_start: app_start?,
                    block_size: block_size?,
                    mcu: k::req_str(ctx, c, "mcu")?,
                    version: k::req_str(ctx, c, "version")?,
                });
            }
            "link" => link = read_link(ctx, c),
            "uid-hash" => {
                k::shape(ctx, c, 1, &[], false);
                uid_hash = k::arg(ctx, c, 0, "the hash").and_then(|e| k::v_int::<u64>(ctx, e));
            }
            "ran" => ran = read_ran(ctx, c),
            "data" => {
                k::shape(
                    ctx,
                    c,
                    0,
                    &["length", "sha256", "window-end", "stopped-at", "reason"],
                    false,
                );
                let length = k::req(ctx, c, "length").and_then(|e| k::v_int::<u64>(ctx, e));
                let sha = k::req_str(ctx, c, "sha256");
                let end = k::req(ctx, c, "window-end").and_then(|e| k::v_int::<u32>(ctx, e));
                let at = k::prop(c, "stopped-at").and_then(|e| k::v_int::<u32>(ctx, e));
                let reason = k::opt_str(ctx, c, "reason").flatten();
                let stopped = match (at, reason) {
                    (Some(a), Some(r)) => Some((a, r)),
                    (None, None) => None,
                    _ => {
                        ctx.err(
                            c.span().offset(),
                            "`data` takes `stopped-at=` and `reason=` together",
                        );
                        None
                    }
                };
                if let Some(s) = &sha
                    && (s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
                {
                    ctx.err(c.span().offset(), "`sha256=` is 64 hex digits");
                }
                data = Some((length?, sha?, end?, stopped));
            }
            _ => k::unknown_child(ctx, "firmware-backup", c, ROOT_CHILDREN),
        }
    }
    for (have, name) in [
        (taken.is_some(), "taken"),
        (board.is_some(), "board"),
        (chip.is_some(), "chip"),
        (katapult.is_some(), "katapult"),
        (link.is_some(), "link"),
        (ran.is_some(), "ran"),
        (data.is_some(), "data"),
    ] {
        if !have && !seen.iter().any(|s| s == name) {
            k::missing(ctx, root, name);
        }
    }
    let (taken, tool) = taken?;
    let (chip, family) = chip?;
    let (length, sha256, window_end, stopped) = data?;
    let (device, config) = match device {
        Some((d, c)) => (Some(d), c),
        None => (None, None),
    };
    Some(BackupRecord {
        taken,
        tool,
        device,
        config,
        board: board?,
        chip,
        family,
        katapult: katapult?,
        link: link?,
        uid_hash,
        ran: ran?,
        length,
        sha256,
        window_end,
        stopped,
    })
}

fn read_link(ctx: &mut kiseki_kdl::Ctx<'_>, c: &KdlNode) -> Option<LinkRec> {
    use kiseki_kdl as k;
    let kind = k::arg(ctx, c, 0, "the link kind").and_then(|e| k::v_str(ctx, e))?;
    match kind.as_str() {
        "usb" => {
            k::shape(
                ctx,
                c,
                1,
                &["usb-path", "usb-id", "serial", "katapult-serial"],
                false,
            );
            Some(LinkRec::Usb {
                usb_path: k::opt_str(ctx, c, "usb-path")?,
                usb_id: k::opt_str(ctx, c, "usb-id")?,
                serial: k::opt_str(ctx, c, "serial")?,
                katapult_serial: k::opt_str(ctx, c, "katapult-serial")?,
            })
        }
        "can" => {
            k::shape(ctx, c, 1, &["interface", "katapult-uuid"], false);
            Some(LinkRec::Can {
                interface: k::req_str(ctx, c, "interface")?,
                katapult_uuid: k::req_str(ctx, c, "katapult-uuid")?,
            })
        }
        "uart" => {
            k::shape(ctx, c, 1, &["path", "baud"], false);
            let path = k::req_str(ctx, c, "path");
            let baud = k::req(ctx, c, "baud").and_then(|e| k::v_pos_u32(ctx, e));
            Some(LinkRec::Uart {
                path: path?,
                baud: baud?,
            })
        }
        other => {
            ctx.err(
                c.span().offset(),
                format!("unknown link kind `{other}`: usb, can or uart"),
            );
            None
        }
    }
}

fn read_ran(ctx: &mut kiseki_kdl::Ctx<'_>, c: &KdlNode) -> Option<Ran> {
    use kiseki_kdl as k;
    let kind = k::arg(ctx, c, 0, "what ran").and_then(|e| k::v_str(ctx, e))?;
    if kind == "kiseki" {
        k::shape(ctx, c, 1, &["device-id", "build-hash", "image-id"], false);
        let device_id = k::req_str(ctx, c, "device-id");
        let build_hash = k::req(ctx, c, "build-hash").and_then(|e| k::v_int::<u64>(ctx, e));
        let image = k::req_str(ctx, c, "image-id")?;
        let image_id = if image == "none" {
            Some(kiseki_proto::ImageId::NONE)
        } else {
            u32::from_str_radix(&image, 16)
                .ok()
                .filter(|_| image.len() == 8)
                .map(kiseki_proto::ImageId::from_u32)
        };
        if image_id.is_none() {
            ctx.err(c.span().offset(), "`image-id=` is 8 hex digits or \"none\"");
        }
        return Some(Ran::Kiseki {
            device_id: device_id?,
            build_hash: build_hash?,
            image_id: image_id?,
        });
    }
    if kind == "klipper" {
        k::shape(ctx, c, 1, &["evidence", "version", "mcu"], false);
        return Some(Ran::Klipper {
            evidence: k::req_str(ctx, c, "evidence")?,
            version: k::opt_str(ctx, c, "version")?,
            mcu: k::opt_str(ctx, c, "mcu")?,
        });
    }
    k::shape(ctx, c, 1, &["evidence"], false);
    let evidence = k::req_str(ctx, c, "evidence")?;
    match kind.as_str() {
        "other" => Some(Ran::Other { evidence }),
        "unknown" => Some(Ran::Unknown { evidence }),
        other => {
            ctx.err(
                c.span().offset(),
                format!("unknown `ran` kind `{other}`: kiseki, klipper, other or unknown"),
            );
            None
        }
    }
}

/// `path` with `.<pid>.<ext>` added to its file name: a name of this run's
/// own, so a file of the user's is never taken for it.
fn tmp_of(path: &Path, ext: &str) -> PathBuf {
    let mut n = path.file_name().unwrap_or_default().to_os_string();
    n.push(format!(".{}.{ext}", std::process::id()));
    path.with_file_name(n)
}

/// Write `bytes` to `path`'s temporary sibling (created new, never over a
/// file) and fsync it.
fn write_tmp(path: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    let tmp = tmp_of(path, "tmp");
    let r = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()
    })();
    r.map_err(|e| {
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            let _ = std::fs::remove_file(&tmp);
        }
        format!("{}: {e} (no backup file was written)", tmp.display())
    })?;
    Ok(tmp)
}

/// Put the temporary file `tmp` at `dest`. `replace`: it takes the place of
/// whatever is there (`rename`; the temporary name is gone). Otherwise
/// nothing may be there, a dangling symbolic link included: `link` fails
/// with `AlreadyExists` and `tmp` stays for the caller to remove.
fn place(tmp: &Path, dest: &Path, replace: bool) -> std::io::Result<()> {
    if replace {
        return std::fs::rename(tmp, dest);
    }
    match std::fs::hard_link(tmp, dest) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
            // No hard links here (a FAT stick): the check is all there is.
            if std::fs::symlink_metadata(dest).is_ok() {
                return Err(std::io::ErrorKind::AlreadyExists.into());
            }
            std::fs::rename(tmp, dest).map_err(|_| e)
        }
        r => r,
    }
}

/// Write the pair: both temporary files written and fsynced, then the
/// record put in place and the raw file last (so a raw file never appears
/// without its record), then the directory fsynced. `replace`: the user
/// agreed to overwrite what is there; otherwise a file that appeared since
/// the check is kept, and the data read stays in the temporary files, named
/// in the error. The error says what is on disk.
pub fn store_pair(
    bin: &Path,
    record: &Path,
    data: &[u8],
    text: &str,
    replace: bool,
) -> Result<(), String> {
    let tb = write_tmp(bin, data)?;
    let tr = match write_tmp(record, text.as_bytes()) {
        Ok(t) => t,
        Err(e) => {
            let _ = std::fs::remove_file(&tb);
            return Err(e);
        }
    };
    let rm = |p: &Path| {
        let _ = std::fs::remove_file(p);
    };
    let appeared = |f: &Path| {
        format!(
            "{} appeared while the board was read and is not overwritten; the data read is kept in {} and {} \
             (rename them when the name is free)",
            f.display(),
            tb.display(),
            tr.display()
        )
    };
    if let Err(e) = place(&tr, record, replace) {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            return Err(appeared(record));
        }
        rm(&tb);
        rm(&tr);
        return Err(format!(
            "{}: {e} (no backup file was written)",
            record.display()
        ));
    }
    if let Err(e) = place(&tb, bin, replace) {
        if replace {
            rm(&tb);
            return Err(format!(
                "{}: {e}; {} was replaced and {} was not, so an old raw file there does not match its record",
                bin.display(),
                record.display(),
                bin.display()
            ));
        }
        rm(record);
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            return Err(appeared(bin));
        }
        rm(&tb);
        rm(&tr);
        return Err(format!(
            "{}: {e} (no backup file was written)",
            bin.display()
        ));
    }
    if !replace {
        rm(&tb);
        rm(&tr);
    }
    if let Some(dir) = bin.parent().filter(|d| !d.as_os_str().is_empty())
        && let Ok(d) = std::fs::File::open(dir)
    {
        let _ = d.sync_all();
    }
    Ok(())
}

/// Before anything is sent to the board: the files of `--out`, an existing
/// one overwritten only on `--yes` or a terminal's yes, and the directory
/// writable. `Err`: refused, nothing touched.
pub(crate) fn prepare(
    p: &FlashPlan,
    env: &mut dyn Env,
    spec: &BackupSpec,
) -> Result<Files, Failure> {
    let files = Files::of(&spec.out).map_err(Failure::refused)?;
    // `symlink_metadata`: a dangling symbolic link is a file in the way.
    let existing: Vec<String> = files
        .all()
        .iter()
        .filter(|f| std::fs::symlink_metadata(f).is_ok())
        .map(|f| f.display().to_string())
        .collect();
    // A run of every device asked once for all of them.
    if !existing.is_empty() && !spec.overwrite_approved.get() {
        if p.request.yes {
            env.notice(&format!(
                "Overwriting {} (--yes) once the read is complete",
                existing.join(", ")
            ));
        } else if env.interactive() {
            env.notice(&format!(
                "{} already exist{}: the backup replaces {} once the read is complete",
                existing.join(", "),
                if existing.len() == 1 { "s" } else { "" },
                if existing.len() == 1 { "it" } else { "them" }
            ));
            if !env.confirm("Overwrite?") {
                return Err(Failure::refused("not overwritten"));
            }
        } else {
            return Err(Failure::refused(
                Message::error(format!(
                    "{} already exist{} and there is no terminal to ask whether to overwrite",
                    existing.join(", "),
                    if existing.len() == 1 { "s" } else { "" }
                ))
                .help("name another --out, or give --yes to overwrite"),
            ));
        }
        spec.overwrite_approved.set(true);
    }
    // The directory must take a file before the board is reset.
    probe_dir(&spec.out)?;
    Ok(files)
}

/// Whether the directory of `out` (`NAME.bin`) takes a file: one is
/// created there and removed. `Err`: refused, nothing touched.
pub(crate) fn probe_dir(out: &Path) -> Result<(), Failure> {
    let probe = tmp_of(out, "probe");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .and_then(|_| std::fs::remove_file(&probe))
        .map_err(|e| Failure::refused(format!("--out {}: cannot write there ({e})", out.display())))
}

/// The record of a read.
fn record(
    p: &FlashPlan,
    spec: &BackupSpec,
    info: &ConnectInfo,
    origin: &Origin,
    data: &[u8],
    stopped: Option<(u32, String)>,
) -> BackupRecord {
    let t = &p.target;
    BackupRecord {
        taken: spec.taken.clone(),
        tool: spec.tool.clone(),
        device: t.device.clone(),
        config: spec.config.clone(),
        board: t.board.clone(),
        chip: t.chip.clone(),
        family: family_of(&t.chip),
        katapult: info.clone(),
        link: origin.link.clone(),
        uid_hash: origin.uid_hash,
        ran: origin.ran.clone(),
        length: data.len() as u64,
        sha256: sha256_hex(data),
        window_end: t.flash_end,
        stopped,
    }
}

/// The read inside the Katapult session, after CONNECT and its checks:
/// every block of the window, the pair written, then COMPLETE. Nothing is
/// written to the board. `Ok`: the pair is written (COMPLETE may not have
/// been acknowledged: the come-back check decides). On an interrupt
/// COMPLETE is sent and no file written; on a read that ends early the
/// blocks read so far are written as the partial pair (when there are
/// any) and COMPLETE is tried.
#[allow(clippy::too_many_arguments)]
pub(crate) fn session(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    c: &mut Client<Box<dyn Port>>,
    info: &ConnectInfo,
    at: &str,
    again: &str,
    origin: &Origin,
) -> Result<(), Failure> {
    let Some(spec) = &p.request.backup else {
        return Err(Failure::refused("not a backup"));
    };
    let files = Files::of(&spec.out).map_err(Failure::refused)?;
    let complete = |c: &mut Client<Box<dyn Port>>| match c.complete() {
        Ok(()) => "COMPLETE was sent: its firmware should start again".to_string(),
        Err(e) => format!(
            "COMPLETE failed ({e}): it waits in Katapult, or hangs there (power-cycle it to start its firmware)"
        ),
    };
    let start = info.app_start;
    let end = p.target.flash_end;
    let block = info.block_size as usize;
    let span = end.saturating_sub(start) as usize;
    if span == 0 || !span.is_multiple_of(block) {
        let r = complete(c);
        return Err(failed_nothing_written(
            Message::error(format!(
                "refused before reading: the window {start:#010x}..{end:#010x} is not a whole number of Katapult's \
                 {block}-byte blocks"
            ))
            .detail(format!("nothing was read or written; {r}")),
        ));
    }
    let total = span / block;
    env.gap();
    let l = format!(
        "reading {span} bytes ({total} blocks of {block}) from {} to {end:#010x} (the board file's flash end):",
        kiseki_term::bold(format!("{start:#010x}"))
    );
    env.line(&l);
    let wr = {
        let env_ro: &dyn Env = env;
        client::read_window(
            c,
            start,
            end,
            block,
            &mut || env_ro.interrupted(),
            &mut |ph, d, t| env_ro.progress(ph, d, t),
        )
    };
    match wr.stopped {
        None => {
            let data = trimmed(&wr.data, block);
            let rec = record(p, spec, info, origin, data, None);
            let replace = spec.overwrite_approved.get();
            if let Err(e) = store_pair(&files.bin, &files.record, data, &rec.to_kdl(), replace) {
                let r = complete(c);
                return Err(failed_nothing_written(
                    Message::error(format!("the backup was read but could not be written: {e}"))
                        .detail(format!("nothing was written to {name}; {r}")),
                ));
            }
            // The question covered the partial pair of an earlier run too.
            for f in [&files.partial_bin, &files.partial_record] {
                let _ = std::fs::remove_file(f);
            }
            env.gap();
            env.line(&format!(
                "Read {total} blocks ({} resends); kept {} bytes up to the last block that is not erased",
                c.stats.resends,
                data.len()
            ));
            env.line(&format!(
                "Wrote {} (sha256 {})",
                kiseki_term::bold(files.bin.display()),
                rec.sha256
            ));
            env.line(&format!("Wrote {}", files.record.display()));
            if let Err(e) = c.complete() {
                // The bootloader resets right after its reply, so the reply
                // can be lost with the device: the come-back check decides.
                env.notice(&format!(
                    "COMPLETE was not acknowledged ({e}): checking whether its firmware started"
                ));
            }
            Ok(())
        }
        Some((addr, ReadStop::Interrupted)) => {
            let r = complete(c);
            Err(failed_nothing_written(
                Message::error(format!(
                    "backup interrupted at {addr:#010x}: no backup files were written"
                ))
                .detail(format!("nothing was written to {name}; {r}")),
            ))
        }
        Some((addr, ReadStop::Failed(e))) => {
            let silent = matches!(e, KError::Silent { .. } | KError::NoReply { .. });
            let layout = match &e {
                KError::Layout { assumption, .. } => Some(*assumption),
                _ => None,
            };
            let partial = if wr.data.is_empty() {
                "no backup files were written (no block was read)".to_string()
            } else {
                let rec = record(p, spec, info, origin, &wr.data, Some((addr, e.to_string())));
                match store_pair(
                    &files.partial_bin,
                    &files.partial_record,
                    &wr.data,
                    &rec.to_kdl(),
                    spec.overwrite_approved.get(),
                ) {
                    Ok(()) => format!(
                        "the {} bytes read before it were written as {} and {} (a partial backup: restore refuses it){}",
                        wr.data.len(),
                        files.partial_bin.display(),
                        files.partial_record.display(),
                        if files.bin.exists() {
                            format!("; the earlier backup {} is kept", files.bin.display())
                        } else {
                            String::new()
                        }
                    ),
                    Err(we) => format!("the partial backup could not be written either: {we}"),
                }
            };
            let r = complete(c);
            let hang = silent.then(|| {
                format!(
                    "Katapult reads any address it is asked for, and an address the chip does not map hangs it until a \
                     reset: if {addr:#010x} is past {}'s real flash (the board file states it ends at {end:#010x}), \
                     that is what happened ({}); power-cycle {name}: nothing was written, its firmware starts",
                    p.target.chip,
                    Assumption::WindowMapped
                )
            });
            Err(failed_nothing_written(
                Message::error(format!(
                    "the backup read of {name} on {at} ended at {addr:#010x} ({e})"
                ))
                .detail(partial)
                .detail(format!("nothing was written to {name}; {r}"))
                .detail_opt(hang)
                .detail_opt(crate::katflow::layout_note(layout))
                .detail(again),
            ))
        }
    }
}

/// A failure after the board was reset with nothing written to it.
fn failed_nothing_written(m: Message) -> Failure {
    Failure {
        kind: ExitKind::Failed,
        message: Box::new(m),
        nothing: Some(NOTHING_WRITTEN),
    }
}

/// The plan the come-back check of a board that ran Kiseki uses: it must
/// come back under the id it had, with the build hash and image id it had.
pub(crate) fn as_it_ran(
    p: &FlashPlan,
    device_id: &str,
    build_hash: u64,
    image_id: kiseki_proto::ImageId,
) -> FlashPlan {
    let mut q = p.clone();
    q.target.build_hash = build_hash;
    q.image_id = Some(image_id);
    q.new_id = Some(device_id.to_string());
    q
}

/// The end of a backup run: the come-back check's result `r` (`Ok` its
/// line), said as the backup's success, or its failure with the files the
/// backup wrote.
pub(crate) fn finish(
    p: &FlashPlan,
    name: &str,
    r: Result<String, Failure>,
) -> Result<String, Failure> {
    if let Some(spec) = &p.request.restore {
        return crate::restore::finish(spec, name, r);
    }
    let bin = p
        .request
        .backup
        .as_ref()
        .and_then(|s| Files::of(&s.out).ok());
    let shown = bin
        .as_ref()
        .map(|f| format!("{} and {}", f.bin.display(), f.record.display()))
        .unwrap_or_default();
    match r {
        Ok(line) => Ok(format!("Backup of {name} written: {shown}. {line}")),
        Err(mut f) => {
            *f.message = (*f.message)
                .clone()
                .detail(format!("the backup itself is complete: {shown}"));
            Err(f)
        }
    }
}

/// The come-back check of a board that did not run Kiseki (or was found
/// waiting), on USB: a USB serial device that is not Katapult appears on
/// the board's USB port path. A board whose USB path is unknown is not
/// checked (a notice says so).
pub(crate) fn come_back_usb_other(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    usb: Option<&str>,
    origin: &Origin,
) -> Result<String, Failure> {
    let Some(usb) = usb else {
        env.notice(&format!(
            "{name}'s USB port path is not known: whether its firmware started is not checked"
        ));
        return Ok("Its firmware should start (not checked)".into());
    };
    let (was, serial) = match &origin.link {
        LinkRec::Usb { usb_id, serial, .. } => (usb_id.clone(), serial.clone()),
        _ => (None, None),
    };
    // A restore: the recorded firmware's serial number must come back (a
    // backup's come-back check names a difference only).
    let restore = p.request.restore.is_some();
    let clock = env.clock();
    let end = clock.now() + p.timeouts.come_back;
    let mut other: Option<String> = None;
    loop {
        let ttys = env.usb_ttys();
        for t in ttys
            .iter()
            .filter(|t| t.usb_path == usb && !t.is_katapult())
        {
            let same = serial.is_none() || t.serial == serial;
            if restore && !same {
                other = Some(format!(
                    "{} ({}, serial number {})",
                    t.node.display(),
                    t.usb_id,
                    t.serial.as_deref().unwrap_or("none")
                ));
                continue;
            }
            if let Some(w) = was.as_deref().filter(|w| *w != t.usb_id) {
                env.notice(&format!(
                    "{} on USB {usb} is {}, not {w} as {}",
                    t.node.display(),
                    t.usb_id,
                    if restore {
                        "the backup recorded"
                    } else {
                        "before the backup"
                    }
                ));
            }
            let mut line = format!(
                "{name} is back on USB {usb} as {}{} ({})",
                t.usb_id,
                t.serial
                    .as_deref()
                    .filter(|_| serial.is_some())
                    .map(|s| format!(", serial number {s}"))
                    .unwrap_or_default(),
                t.node.display()
            );
            if restore && matches!(origin.ran, Ran::Klipper { .. } | Ran::Other { .. }) {
                line.push_str(&klipper_answer(p, env, &t.node.display().to_string()));
            } else {
                line.push_str("; what it runs is not checked further");
            }
            return Ok(line);
        }
        if clock.now() >= end || env.interrupted() {
            let what = match (&serial, restore) {
                (Some(s), true) => format!("with the recorded serial number {s}"),
                _ => "other than Katapult".to_string(),
            };
            return Err(Failure::failed(
                Message::error(format!(
                    "no USB serial device {what} appeared on USB {usb}, where {name} was, {}",
                    if env.interrupted() {
                        "before the wait was interrupted".to_string()
                    } else {
                        format!("within {} s", p.timeouts.come_back.as_secs())
                    }
                ))
                .detail_opt(other.map(|o| format!("seen there instead: {o}")))
                .detail(if restore {
                    "it may wait in Katapult (power-cycle it to start what was written)"
                } else {
                    "nothing was written to it; it may wait in Katapult (power-cycle it to start its firmware)"
                }),
            ));
        }
        clock.sleep(p.timeouts.poll);
    }
}

/// After a restore of another firmware: what the device on `node` answers
/// to Klipper's `identify` (only identify is sent), as the end of the
/// come-back line. Not answering is no failure: the device is there.
fn klipper_answer(p: &FlashPlan, env: &mut dyn Env, node: &str) -> String {
    let Ok(mut port) = env.open_klipper(node, 250_000) else {
        return "; it could not be opened for Klipper's identify".into();
    };
    let clock = env.clock();
    let r = crate::klipper::identify(&mut port, &clock, p.timeouts.come_back);
    drop(port);
    match r {
        Ok(d) => format!(
            "; it answers Klipper's identify: app {}, version {}",
            d.app.as_deref().unwrap_or("(none)"),
            d.version.as_deref().unwrap_or("(none)")
        ),
        Err(e) => format!(
            "; it does not answer Klipper's identify ({e}): what it runs is not checked further"
        ),
    }
}

/// The automatic backup's files for this plan: `<dir>/<device>-<stamp>.bin`
/// (the board id without a config's device name). `None`: no automatic
/// backup (not asked for, or a `ks-fw backup` run).
pub(crate) fn auto_files(p: &FlashPlan) -> Option<(Files, &AutoBackup)> {
    let a = p.request.auto_backup.as_ref()?;
    if p.request.no_image() || p.method != Method::Katapult {
        return None;
    }
    let stamp: String = a.taken.chars().filter(|c| *c != '-' && *c != ':').collect();
    let who = p.target.device.as_deref().unwrap_or(&p.target.board);
    let out = a.dir.join(format!("{who}-{stamp}.bin"));
    Files::of(&out).ok().map(|f| (f, a))
}

/// The automatic backup's directory, checked before anything is sent to
/// the board (also by a pre-check): created if missing, it must take a
/// file, and neither file of the pair may exist yet. `Ok(None)`: no
/// automatic backup for this plan (`--no-backup`, a `ks-fw backup` run,
/// another method).
pub(crate) fn check_dir(p: &FlashPlan) -> Result<Option<Files>, Failure> {
    if p.request.no_image() || p.method != Method::Katapult || p.request.no_backup {
        return Ok(None);
    }
    let Some((files, _)) = auto_files(p) else {
        return Ok(None);
    };
    let dir = files.bin.parent().unwrap_or(Path::new("."));
    let refuse = |e: String| {
        Failure::refused(
            Message::error(format!(
                "the backup of its firmware cannot be written to {} ({e}): nothing was sent to it",
                dir.display()
            ))
            .help("name a directory that can be written with --backup-dir DIR, or flash without the backup (--no-backup)"),
        )
    };
    std::fs::create_dir_all(dir).map_err(|e| refuse(e.to_string()))?;
    let probe = tmp_of(&files.bin, "probe");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .and_then(|_| std::fs::remove_file(&probe))
        .map_err(|e| refuse(e.to_string()))?;
    for f in [&files.bin, &files.record] {
        if f.symlink_metadata().is_ok() {
            return Err(refuse(format!("{} exists already", f.display())));
        }
    }
    Ok(Some(files))
}

/// Before a board that did not answer as Kiseki is reset into (or
/// entered in) Katapult for a flash: [`check_dir`], else the flash is
/// refused with nothing touched; a notice says where the backup goes, or
/// that `--no-backup` turned it off. Nothing for a `ks-fw backup` run or a
/// flash without the backup.
pub(crate) fn before_reset(p: &FlashPlan, env: &mut dyn Env) -> Result<(), Failure> {
    if p.request.no_image() || p.method != Method::Katapult {
        return Ok(());
    }
    if p.request.no_backup {
        env.notice("No backup of its firmware is taken before the write (--no-backup)");
        return Ok(());
    }
    let Some(files) = check_dir(p)? else {
        return Ok(());
    };
    env.notice(&format!(
        "Its firmware is read into {} before the write (unless its first block is erased; --no-backup skips it)",
        files.bin.display()
    ));
    Ok(())
}

/// The automatic backup inside a flash's Katapult session, after CONNECT
/// and its checks, before the first block is written: a board that did not
/// answer as Kiseki has its window read into the backup pair. The block at
/// the application start read erased: nothing to keep, a note says so. Any
/// failure (a read that ends early, an interrupt, the pair not written)
/// sends COMPLETE and refuses the flash: nothing was written to the board.
/// A read that ends early leaves no file; a pair name taken meanwhile
/// keeps the data read in its temporary files.
#[allow(clippy::too_many_arguments)]
pub(crate) fn auto_session(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    c: &mut Client<Box<dyn Port>>,
    info: &ConnectInfo,
    at: &str,
    again: &str,
    origin: &Origin,
) -> Result<(), Failure> {
    if matches!(origin.ran, Ran::Kiseki { .. }) {
        return Ok(());
    }
    let Some((files, auto)) = auto_files(p) else {
        return Ok(());
    };
    let refuse = |c: &mut Client<Box<dyn Port>>, m: Message| {
        let r = match c.complete() {
            Ok(()) => "COMPLETE was sent: its firmware should start again".to_string(),
            Err(e) => format!(
                "COMPLETE failed ({e}): it waits in Katapult, or hangs there (power-cycle it to start its firmware)"
            ),
        };
        failed_nothing_written(
            m.detail(format!(
                "the flash is refused: nothing was written to {name}; {r}"
            ))
            .help("run again (a board left in Katapult is found waiting), or flash without the backup (--no-backup)"),
        )
    };
    let start = info.app_start;
    let end = p.target.flash_end;
    let block = info.block_size as usize;
    let span = end.saturating_sub(start) as usize;
    if span == 0 || !span.is_multiple_of(block) {
        return Err(refuse(
            c,
            Message::error(format!(
                "the backup before the write cannot read the window {start:#010x}..{end:#010x}: it is not a whole \
                 number of Katapult's {block}-byte blocks"
            )),
        ));
    }
    let read = |c: &mut Client<Box<dyn Port>>, env: &dyn Env, to: u32| {
        client::read_window(
            c,
            start,
            to,
            block,
            &mut || env.interrupted(),
            &mut |ph, d, t| env.progress(ph, d, t),
        )
    };
    let stop_message = |addr: u32, why: &ReadStop| match why {
        ReadStop::Interrupted => Message::error(format!(
            "interrupted during the backup before the write, at {addr:#010x}: no backup file was written"
        )),
        ReadStop::Failed(e) => {
            let silent = matches!(e, KError::Silent { .. } | KError::NoReply { .. });
            Message::error(format!(
                "the backup read of {name} on {at} ended at {addr:#010x} ({e}): no backup file was written"
            ))
            .detail_opt(silent.then(|| {
                format!(
                    "if {addr:#010x} is past {}'s real flash (the board file states it ends at {end:#010x}), Katapult \
                     hangs until a reset ({}): power-cycle {name}",
                    p.target.chip,
                    Assumption::WindowMapped
                )
            }))
            .detail(again)
        }
    };
    let first = read(c, env, start + block as u32);
    if let Some((addr, why)) = &first.stopped {
        let m = stop_message(*addr, why);
        return Err(refuse(c, m));
    }
    if first.data.iter().all(|&b| b == 0xFF) {
        env.gap();
        env.notice(&format!(
            "No backup: the first block at {start:#010x} is erased (no firmware to keep)"
        ));
        return Ok(());
    }
    env.gap();
    let total = span / block;
    let l = format!(
        "backing up its firmware first: reading {span} bytes ({total} blocks of {block}) from {} to {end:#010x}:",
        kiseki_term::bold(format!("{start:#010x}"))
    );
    env.line(&l);
    let wr = read(c, env, end);
    if let Some((addr, why)) = &wr.stopped {
        let m = stop_message(*addr, why);
        return Err(refuse(c, m));
    }
    let data = trimmed(&wr.data, block);
    let spec = BackupSpec {
        out: files.bin.clone(),
        taken: auto.taken.clone(),
        tool: auto.tool.clone(),
        config: auto.config.clone(),
        overwrite_approved: Default::default(),
    };
    let rec = record(p, &spec, info, origin, data, None);
    if let Err(e) = store_pair(&files.bin, &files.record, data, &rec.to_kdl(), false) {
        return Err(refuse(
            c,
            Message::error(format!(
                "the backup before the write was read but could not be written: {e}"
            )),
        ));
    }
    env.gap();
    env.line(&format!(
        "Backed up {} bytes to {} (sha256 {}) and {}",
        data.len(),
        kiseki_term::bold(files.bin.display()),
        rec.sha256,
        files.record.display()
    ));
    Ok(())
}

/// The `--dry-run` line of a flash's automatic backup, `None` when there is
/// none to describe.
pub(crate) fn describe_auto(p: &FlashPlan) -> Option<String> {
    if p.request.no_image() || p.method != Method::Katapult {
        return None;
    }
    if p.request.no_backup {
        return Some(
            "  backup        none (--no-backup): a board that does not answer as Kiseki is written without a backup"
                .into(),
        );
    }
    // Not the time: the daemon compares two dry runs to see whether the plan
    // changed (`setup.flash.start`).
    let (_, a) = auto_files(p)?;
    let who = p.target.device.as_deref().unwrap_or(&p.target.board);
    let bin = a.dir.join(format!("{who}-<UTC time>.bin"));
    let record = a.dir.join(format!("{who}-<UTC time>{RECORD_SUFFIX}"));
    Some(format!(
        "  backup        a board that does not answer as Kiseki (other firmware, or waiting in Katapult) is first read \
         from the application start to {:#010x} into {} and {}, in the same Katapult session before the first block is \
         written (skipped when its first block is erased); a backup that fails refuses the flash, nothing written",
        p.target.flash_end,
        bin.display(),
        record.display()
    ))
}

/// The `--dry-run` text of a backup.
pub(crate) fn describe(p: &FlashPlan) -> String {
    let t = &p.target;
    let mut s = String::new();
    let mut line = |l: String| {
        s.push_str(&l);
        s.push('\n');
    };
    line(format!("backup plan for {}:", p.name()));
    let link = match t.link {
        crate::LinkClass::Usb => "USB",
        crate::LinkClass::Can => "CAN",
        crate::LinkClass::Uart => "UART",
    };
    line(format!("  method        katapult over {link} ({})", p.why));
    let find = match &p.finding {
        crate::Finding::ById { id, .. } => {
            format!("the Kiseki USB device `{id}` in /dev/serial/by-id")
        }
        crate::Finding::Port(port) => format!(
            "{port}: a Katapult waiting there is read directly; a Kiseki image is asked into Katapult; \
             anything else on a board's own USB gets the 1200-baud touch"
        ),
        crate::Finding::Can { interface, id, .. } => {
            format!("Kiseki discovery on {interface}, device `{id}`, asked into Katapult")
        }
        crate::Finding::KatapultUuid { interface, uuid } => format!(
            "{interface}: the node named by --katapult-uuid {} (waiting in Katapult, or another firmware asked to reboot into it)",
            crate::flow::hex(uuid)
        ),
        crate::Finding::ProbeOnly { why } => why.clone(),
    };
    line(format!("  find          {find}"));
    line("  check         the flash's state checks and confirmations; the board is reset out of whatever it runs".into());
    line(format!(
        "  connect       CONNECT: application start must be {:#010x}, MCU must name {}; else COMPLETE and refused",
        t.app_start, t.chip
    ));
    let span = t.flash_end.saturating_sub(t.app_start);
    line(format!(
        "  read          REQUEST_BLOCK of every block from {:#010x} to {:#010x} ({} KiB, in blocks of the size Katapult reports; 64 bytes on the boards seen), never past it; \
         nothing is written to the board; then COMPLETE",
        t.app_start,
        t.flash_end,
        span / 1024
    ));
    if let Some(spec) = &p.request.backup
        && let Ok(f) = Files::of(&spec.out)
    {
        line(format!(
            "  files         {} (trailing all-0xFF blocks trimmed) and {}; a read that ends early: {} and {}",
            f.bin.display(),
            f.record.display(),
            f.partial_bin.display(),
            f.partial_record.display()
        ));
    }
    line("  come back     the board runs what it ran: a Kiseki image under its id with its build hash and image id; other firmware: \
          a USB device other than Katapult on the same USB path, a CAN node answering as another firmware, a UART port \
          where Katapult no longer answers".into());
    line("  nothing is touched by --dry-run".into());
    s
}

/// The notice before the reset: what is about to happen.
pub(crate) fn purpose(p: &FlashPlan, img: &[u8]) -> String {
    if p.request.backup.is_some() {
        "to back up its firmware (nothing is written to it)".into()
    } else if let Some(spec) = &p.request.restore {
        crate::restore::purpose(spec)
    } else {
        format!("to write {} bytes", img.len())
    }
}

/// The notice for a board already waiting in Katapult.
pub(crate) fn directly(p: &FlashPlan) -> String {
    if p.request.backup.is_some() {
        "Reading its firmware directly".into()
    } else if let Some(spec) = &p.request.restore {
        format!("Writing directly {}", crate::restore::purpose(spec))
    } else {
        "Writing image directly".into()
    }
}

/// Run a backup: refused before anything is touched unless the plan is a
/// Katapult one with [`crate::Request::backup`] set, `--out` is right and
/// the files may be written; then the flash's selection and entry, the read
/// ([`session`]), and the come-back check.
pub fn backup(p: &FlashPlan, env: &mut dyn Env) -> Result<String, Failure> {
    let Some(spec) = &p.request.backup else {
        return Err(Failure::refused("not a backup plan"));
    };
    check_plan(p)?;
    prepare(p, env, spec)?;
    crate::flow::run(p, env, false)
}

/// What a backup refuses from the plan alone, before anything is touched:
/// a board not flashed through Katapult. [`backup`] and the pre-check
/// (`flow::run`, so also a whole printer's check of every device) both
/// call it.
pub(crate) fn check_plan(p: &FlashPlan) -> Result<(), Failure> {
    if p.method != Method::Katapult {
        return Err(Failure::refused(
            Message::error(format!(
                "{}: a backup reads the board through Katapult, and this board is flashed by {} ({})",
                p.name(),
                p.method.name(),
                p.why
            ))
            .help("only a board with Katapult (`bootloader \"katapult\"` in its board file) can be backed up"),
        ));
    }
    Ok(())
}

/// A fresh directory for one test's backup files.
#[cfg(test)]
pub(crate) fn test_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kiseki-backup-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::create_dir_all(&d);
    d
}

/// A backup request writing `dir/<stem>.bin`.
#[cfg(test)]
pub(crate) fn test_request(dir: &Path, stem: &str) -> crate::Request {
    crate::Request {
        backup: Some(BackupSpec {
            out: dir.join(format!("{stem}.bin")),
            taken: "2026-12-19T10:22:31Z".into(),
            tool: "ks-fw test".into(),
            config: Some("printer.kdl".into()),
            overwrite_approved: Default::default(),
        }),
        ..Default::default()
    }
}

/// The record at `path`, read strictly.
#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) fn test_record(path: &Path) -> BackupRecord {
    let text = std::fs::read_to_string(path).unwrap();
    BackupRecord::parse(path, &text).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec() -> BackupRecord {
        BackupRecord {
            taken: "2026-12-19T10:22:31Z".into(),
            tool: "ks-fw 0.1.0".into(),
            device: Some("toolhead".into()),
            config: Some("bigfoot.kdl".into()),
            board: "btt-ebb36-v1.2".into(),
            chip: "STM32G0B1CB".into(),
            family: "stm32g0b1".into(),
            katapult: ConnectInfo {
                protocol: 0x0001_0000,
                app_start: 0x0800_2000,
                block_size: 64,
                mcu: "stm32g0b1xx".into(),
                version: "v0.0.1-96-gbc1ecea".into(),
            },
            link: LinkRec::Can {
                interface: "can0".into(),
                katapult_uuid: "0a1b2c3d4e5f".into(),
            },
            uid_hash: Some(0x1234_5678_90ab_cdef),
            ran: Ran::Kiseki {
                device_id: "toolhead-1a2b".into(),
                build_hash: 0x015c_0944_9abc_def0,
                image_id: kiseki_proto::ImageId::from_u32(0x5d03_b7f1),
            },
            length: 131_072,
            sha256: "9f".repeat(32),
            window_end: 0x0802_0000,
            stopped: None,
        }
    }

    #[test]
    fn record_round_trips() {
        let f = Path::new("x.backup.kdl");
        let mut r = rec();
        assert_eq!(BackupRecord::parse(f, &r.to_kdl()).unwrap(), r);
        r.device = None;
        r.config = None;
        r.uid_hash = None;
        r.link = LinkRec::Usb {
            usb_path: Some("1-1.3".into()),
            usb_id: None,
            serial: None,
            katapult_serial: None,
        };
        assert_eq!(BackupRecord::parse(f, &r.to_kdl()).unwrap(), r);
        r.link = LinkRec::Usb {
            usb_path: Some("1-1.3".into()),
            usb_id: Some("1d50:614e".into()),
            serial: Some("4B0012AbC".into()),
            katapult_serial: Some("katapult-0123".into()),
        };
        assert!(
            r.to_kdl().contains(
                "link \"usb\" usb-path=\"1-1.3\" usb-id=\"1d50:614e\" serial=\"4B0012AbC\" katapult-serial=\"katapult-0123\""
            ),
            "{}",
            r.to_kdl()
        );
        r.ran = Ran::Other {
            evidence: "does not answer \"Identify\"".into(),
        };
        r.stopped = Some((0x0801_1000, "no reply".into()));
        assert_eq!(BackupRecord::parse(f, &r.to_kdl()).unwrap(), r);
        r.link = LinkRec::Uart {
            path: "/dev/ttyS1".into(),
            baud: 250_000,
        };
        r.ran = Ran::Unknown {
            evidence: "already waiting".into(),
        };
        assert_eq!(BackupRecord::parse(f, &r.to_kdl()).unwrap(), r);
        r.ran = Ran::Klipper {
            evidence: "identify: app Klipper".into(),
            version: Some("v0.13.0-42".into()),
            mcu: Some("stm32f407xx".into()),
        };
        assert!(
            r.to_kdl()
                .contains("version=\"v0.13.0-42\" mcu=\"stm32f407xx\"")
        );
        assert_eq!(BackupRecord::parse(f, &r.to_kdl()).unwrap(), r);
    }

    #[test]
    fn device_strings_the_format_forbids_round_trip() {
        let f = Path::new("x.backup.kdl");
        for v in [
            "a\"b\\c\n\0",
            "v\u{2066}x",
            "\u{feff}x",
            "x\u{200e}",
            "\u{202e}",
        ] {
            let mut r = rec();
            r.katapult.version = v.into();
            r.ran = Ran::Other { evidence: v.into() };
            assert_eq!(BackupRecord::parse(f, &r.to_kdl()).unwrap(), r, "{v:?}");
        }
    }

    fn pair_dir(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let d = test_dir(name);
        (d.clone(), d.join("a.bin"), d.join("a.backup.kdl"))
    }

    #[test]
    fn a_pair_is_stored_and_no_temporary_file_is_left() {
        let (d, bin, rec) = pair_dir("store-ok");
        store_pair(&bin, &rec, b"data", "text", false).unwrap();
        assert_eq!(std::fs::read(&bin).unwrap(), b"data");
        assert_eq!(std::fs::read(&rec).unwrap(), b"text");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2);
        // replacing is allowed when approved
        store_pair(&bin, &rec, b"new", "t2", true).unwrap();
        assert_eq!(std::fs::read(&bin).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2);
    }

    #[test]
    fn a_file_that_appeared_is_not_overwritten() {
        let (d, bin, rec) = pair_dir("store-race");
        std::fs::write(&bin, "theirs").unwrap();
        let e = store_pair(&bin, &rec, b"data", "text", false).unwrap_err();
        assert!(e.contains("appeared") && e.contains(".tmp"), "{e}");
        assert_eq!(std::fs::read(&bin).unwrap(), b"theirs");
        // the record that was put in place is taken back; the data is kept
        assert!(!rec.exists());
        let kept: Vec<_> = std::fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp"))
            .collect();
        assert_eq!(kept.len(), 2, "{kept:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_symlink_is_not_replaced_without_approval() {
        let (d, bin, rec) = pair_dir("store-dangling");
        std::os::unix::fs::symlink(d.join("nowhere"), &rec).unwrap();
        let e = store_pair(&bin, &rec, b"data", "text", false).unwrap_err();
        assert!(e.contains("appeared"), "{e}");
        assert!(!d.join("nowhere").exists());
        assert!(!bin.exists());
        assert!(std::fs::symlink_metadata(&rec).unwrap().is_symlink());
    }

    #[test]
    fn a_user_file_named_like_a_temporary_file_is_left_alone() {
        let (d, bin, rec) = pair_dir("store-tmp");
        std::fs::write(d.join("a.bin.tmp"), "mine").unwrap();
        store_pair(&bin, &rec, b"data", "text", false).unwrap();
        assert_eq!(std::fs::read(d.join("a.bin.tmp")).unwrap(), b"mine");
    }

    #[test]
    fn a_failed_second_rename_says_what_is_on_disk() {
        let (d, bin, rec) = pair_dir("store-rename");
        // the raw file's place is a non-empty directory: its rename fails
        // after the record's succeeded
        std::fs::create_dir(&bin).unwrap();
        std::fs::write(bin.join("x"), "x").unwrap();
        let e = store_pair(&bin, &rec, b"data", "text", true).unwrap_err();
        assert!(
            e.contains("was replaced") && e.contains("does not match"),
            "{e}"
        );
        assert!(rec.exists());
        let tmps = std::fs::read_dir(&d)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".tmp")
            })
            .count();
        assert_eq!(tmps, 0);
    }

    #[test]
    fn the_reader_is_strict() {
        let f = Path::new("x.backup.kdl");
        let text = rec().to_kdl();
        let bad = [
            text.replace("    board ", "    extra 1\n    board "),
            text.replace("version=1", "version=2"),
            text.replace(" family=", " colour=\"red\" family="),
            text.replace("    chip ", "    // chip "),
            text.replace("window-end=", "stopped-at=0x08000000 window-end="),
            text.replace("\"kiseki\"", "\"marlin\""),
            format!("{text}other-node\n"),
        ];
        for b in bad {
            let e = BackupRecord::parse(f, &b);
            assert!(e.is_err(), "accepted:\n{b}");
        }
        let e = BackupRecord::parse(f, &text.replace("    board ", "    extra 1\n    board "))
            .unwrap_err()
            .to_string();
        assert!(e.contains("unknown node `extra`"), "{e}");
    }

    #[test]
    fn trimming_keeps_up_to_the_last_written_block() {
        let mut d = vec![0xFF; 64 * 8];
        d[3] = 1;
        d[64 * 4 + 7] = 2;
        assert_eq!(trimmed(&d, 64).len(), 64 * 5);
        assert_eq!(trimmed(&[0xFF; 256], 64).len(), 64, "one block is kept");
        assert_eq!(trimmed(&[], 64).len(), 0);
        let full = vec![0u8; 128];
        assert_eq!(trimmed(&full, 64).len(), 128);
    }

    #[test]
    fn out_names() {
        let f = Files::of(Path::new("dir/toolhead.bin")).unwrap();
        assert_eq!(f.record, Path::new("dir/toolhead.backup.kdl"));
        assert_eq!(f.partial_bin, Path::new("dir/toolhead.partial.bin"));
        assert_eq!(
            f.partial_record,
            Path::new("dir/toolhead.partial.backup.kdl")
        );
        for bad in ["toolhead", "toolhead.img", ".bin", "dir/"] {
            assert!(Files::of(Path::new(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn sha256_of_nothing() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
