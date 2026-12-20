// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The firmware restore (`ks-fw restore FILE`): a backup pair
//! (`NAME.bin` + `NAME.backup.kdl`, [`crate::backup`]) written back through
//! Katapult.
//!
//! The pair is read and checked before anything is touched ([`load`]: the
//! partner file, the record read strictly, no partial pair, length and
//! sha256 as recorded), then against the board ([`check_plan`]: chip
//! family, application start, link kind, the extent). The board is selected
//! and entered into Katapult by the flash paths with
//! [`crate::Request::restore`] set, with every confirmation of a flash. The
//! board's identity is checked against the record where the link shows it:
//! before the reset, the chip id's hash of a board running Kiseki and the
//! USB serial number of the same firmware ([`check_before`]), or the
//! Katapult CAN UUID ([`check_uuid`]); after CONNECT, block size,
//! application start, Katapult's USB serial number and CAN UUID
//! ([`check_session`]; a mismatch sends COMPLETE, nothing written). A
//! record of another board id or device name is written only when one of
//! these matched; when none could be compared, the identity is unchecked
//! and asked ([`unchecked_identity`]). Then
//! every block up to the record's length is sent (all-0xFF blocks too:
//! Katapult erases a page only when its first block arrives), every block
//! is read back and its sha256 compared with the record before COMPLETE.
//! Pages past the restored length are left as they are. The come-back
//! check expects what the record says ran ([`expected`]).
//! Design: `docs/proposals/firmware-backup-proposal.md`.

use crate::backup::{BackupRecord, LinkRec, Origin, RECORD_SUFFIX, Ran, sha256_hex};
use crate::env::Env;
use crate::katapult::proto::ConnectInfo;
use crate::{Failure, FlashPlan, LinkClass, Method};
use kiseki_term::Message;
use std::path::{Path, PathBuf};

/// The backup pair a restore writes, read and checked ([`load`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreSpec {
    /// `NAME.bin`.
    pub bin: PathBuf,
    /// `NAME.backup.kdl`.
    pub record_file: PathBuf,
    /// The record.
    pub record: BackupRecord,
    /// The raw bytes (`record.length` of them, their sha256 the record's).
    pub data: Vec<u8>,
    /// A whole printer's restore asked its one question and it was
    /// answered: it stands for this board's plain question only (never for
    /// an unknown state, an unchecked identity or a board's warnings).
    pub confirmed: bool,
}

/// The pair of `file` (either half): `(NAME.bin, NAME.backup.kdl)`.
pub fn pair_of(file: &Path) -> Result<(PathBuf, PathBuf), String> {
    let name = file.file_name().and_then(|f| f.to_str()).unwrap_or("");
    let stem = name
        .strip_suffix(RECORD_SUFFIX)
        .or_else(|| name.strip_suffix(".bin"))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            format!(
                "{}: a backup is restored from NAME.bin or NAME{RECORD_SUFFIX} (the pair `ks-fw backup` writes)",
                file.display()
            )
        })?;
    Ok((
        file.with_file_name(format!("{stem}.bin")),
        file.with_file_name(format!("{stem}{RECORD_SUFFIX}")),
    ))
}

/// Read the pair of `file` and check it by itself: the partner exists, the
/// record reads strictly, it is not a partial read, the raw file has the
/// recorded length (a whole number of Katapult's blocks) and sha256.
/// Nothing is touched; a refusal names the file.
pub fn load(file: &Path) -> Result<RestoreSpec, Failure> {
    let (bin, record_file) = pair_of(file).map_err(Failure::refused)?;
    let partial = |p: &Path| {
        p.file_name()
            .and_then(|f| f.to_str())
            .is_some_and(|f| f.contains(".partial."))
    };
    if partial(&bin) {
        return Err(Failure::refused(
            Message::error(format!(
                "{} is a partial backup (the read ended early): it is never restored",
                bin.display()
            ))
            .help("restore a complete backup, or take one again with `ks-fw backup`"),
        ));
    }
    for (f, partner) in [(&bin, &record_file), (&record_file, &bin)] {
        if !partner.is_file() {
            return Err(Failure::refused(format!(
                "{}: its partner {} is missing: a backup is restored only as the pair `ks-fw backup` wrote",
                f.display(),
                partner.display()
            )));
        }
    }
    let text = std::fs::read_to_string(&record_file)
        .map_err(|e| Failure::refused(format!("{}: {e}", record_file.display())))?;
    let record = BackupRecord::parse(&record_file, &text).map_err(|e| {
        Failure::refused(
            Message::error(format!(
                "{} cannot be read as a backup record",
                record_file.display()
            ))
            .detail(e.to_string()),
        )
    })?;
    if let Some((addr, why)) = &record.stopped {
        return Err(Failure::refused(format!(
            "{} records a partial read (stopped at {addr:#010x}: {why}): it is never restored",
            record_file.display()
        )));
    }
    let data =
        std::fs::read(&bin).map_err(|e| Failure::refused(format!("{}: {e}", bin.display())))?;
    if data.len() as u64 != record.length {
        return Err(Failure::refused(format!(
            "{} holds {} bytes, its record says {}: the pair does not belong together or the file was changed",
            bin.display(),
            data.len(),
            record.length
        )));
    }
    let sha = sha256_hex(&data);
    if sha != record.sha256 {
        return Err(Failure::refused(format!(
            "{} has sha256 {sha}, its record says {}: the file was changed or damaged",
            bin.display(),
            record.sha256
        )));
    }
    let block = record.katapult.block_size as usize;
    if data.is_empty() || block == 0 || !data.len().is_multiple_of(block) {
        return Err(Failure::refused(format!(
            "{}: {} bytes is not a whole number of the record's {block}-byte blocks: not a backup `ks-fw backup` wrote",
            bin.display(),
            data.len()
        )));
    }
    Ok(RestoreSpec {
        bin,
        record_file,
        record,
        data,
        confirmed: false,
    })
}

/// The link kind a record was read over.
fn link_class(l: &LinkRec) -> LinkClass {
    match l {
        LinkRec::Usb { .. } => LinkClass::Usb,
        LinkRec::Can { .. } => LinkClass::Can,
        LinkRec::Uart { .. } => LinkClass::Uart,
    }
}

fn link_word(l: LinkClass) -> &'static str {
    match l {
        LinkClass::Usb => "USB",
        LinkClass::Can => "CAN",
        LinkClass::Uart => "a UART",
    }
}

/// The record against the board file and link before anything is touched:
/// the Katapult method, the same chip family, application start and link
/// kind, and the image inside the writable window (in Katapult's blocks).
/// A record holding nothing to compare the board's identity by (a UART
/// record, a USB one without serial numbers or chip id's hash) is refused
/// when its board id or device name is not the plan's, and otherwise asked
/// ([`unchecked_identity`]; `check`: a pre-check, nothing asked). With
/// something to compare, another board id or device name is a notice, and
/// [`check_session`] refuses the write unless something matched.
pub(crate) fn check_plan(
    p: &FlashPlan,
    env: &mut dyn Env,
    spec: &RestoreSpec,
    check: bool,
) -> Result<(), Failure> {
    let t = &p.target;
    let r = &spec.record;
    let file = spec.bin.display();
    if p.method != Method::Katapult {
        return Err(Failure::refused(
            Message::error(format!(
                "{}: a restore writes through Katapult, and this board is flashed by {} ({})",
                p.name(),
                p.method.name(),
                p.why
            ))
            .help("only a board with Katapult (`bootloader \"katapult\"` in its board file) can be restored"),
        ));
    }
    if r.family != crate::backup::family_of(&t.chip)
        || !crate::katflow::mcu_matches(&t.chip, &r.katapult.mcu)
    {
        return Err(Failure::refused(format!(
            "{file} is a backup of a {} (Katapult MCU `{}`), {} is a {}: another chip family",
            r.chip,
            r.katapult.mcu,
            p.name(),
            t.chip
        )));
    }
    if r.katapult.app_start != t.app_start {
        return Err(Failure::refused(format!(
            "{file} was read from {:#010x}, {}'s board file puts the application at {:#010x}: the backup is of a board \
             whose Katapult has another application offset",
            r.katapult.app_start,
            p.name(),
            t.app_start
        )));
    }
    let was = link_class(&r.link);
    if was != t.link {
        return Err(Failure::refused(format!(
            "{file} was read over {}, {} is reached over {}: the identity checks of the record do not apply",
            link_word(was),
            p.name(),
            link_word(t.link)
        )));
    }
    crate::katflow::check_extent(
        r.katapult.app_start,
        r.katapult.block_size,
        spec.data.len(),
        t.flash_end,
    )
    .map_err(|why| Failure::refused(format!("{file} does not fit {}'s flash: {why}", p.name())))?;
    let diffs = differences(p, r);
    if !identity_datum(r) {
        let why = format!(
            "its record holds no serial number, Katapult UUID or chip id's hash to compare over {}",
            link_word(was)
        );
        if !diffs.is_empty() {
            return Err(Failure::refused(
                Message::error(format!(
                    "{file} was {}, and which board this is cannot be checked ({why}): a backup of another board or \
                     device is not restored unchecked",
                    diffs.join(" and ")
                ))
                .help(
                    "restore it with the printer config and --device of the board it was read from, or restore this \
                     board's own backup",
                ),
            ));
        }
        return unchecked_identity(p, env, spec, &why, check);
    }
    for d in diffs {
        env.notice(&format!(
            "{file} was {d}: it is written only if a serial number, Katapult UUID or chip id's hash of the board matches \
             the record"
        ));
    }
    Ok(())
}

/// The record's board id and device name against the plan's, as text.
fn differences(p: &FlashPlan, r: &BackupRecord) -> Vec<String> {
    let t = &p.target;
    let mut v = Vec::new();
    if r.board != t.board {
        v.push(format!(
            "read from board {}, this is board {}",
            r.board, t.board
        ));
    }
    if let (Some(d), Some(now)) = (&r.device, &t.device)
        && d != now
    {
        v.push(format!("read from device `{d}`, this is device `{now}`"));
    }
    v
}

/// Whether the record holds anything the board's identity can be compared
/// by: the CAN UUID, a USB serial number (the firmware's or Katapult's), or
/// the chip id's hash. Whether one is compared is known only on the way
/// ([`check_session`]).
fn identity_datum(r: &BackupRecord) -> bool {
    r.uid_hash.is_some()
        || match &r.link {
            LinkRec::Can { .. } => true,
            LinkRec::Usb {
                serial,
                katapult_serial,
                ..
            } => serial.is_some() || katapult_serial.is_some(),
            LinkRec::Uart { .. } => false,
        }
}

/// A restore whose board identity is not compared with the record (`why`):
/// asked on a terminal, `--yes --accept-unknown-state` without one,
/// otherwise refused. A pre-check (`check`) asks nothing. This question is
/// the board's own: a whole printer's one question does not answer it.
pub(crate) fn unchecked_identity(
    p: &FlashPlan,
    env: &mut dyn Env,
    spec: &RestoreSpec,
    why: &str,
    check: bool,
) -> Result<(), Failure> {
    let name = p.name();
    let req = &p.request;
    let file = spec.bin.display();
    env.notice(&format!(
        "Which board {name} is is not checked against {file}: {why}"
    ));
    if req.yes && req.accept_unknown_state {
        env.line("--yes with --accept-unknown-state: continuing");
        return Ok(());
    }
    if !env.interactive() {
        return Err(Failure::refused(
            Message::error(format!(
                "{name}: identity not checked ({why}) and no terminal to ask"
            ))
            .help(format!(
                "run it on a terminal, or, once you are sure this is the board {file} was read from, with --yes \
                 --accept-unknown-state"
            )),
        ));
    }
    if check {
        return Ok(());
    }
    crate::flow::stop_if_interrupted(env, &name)?;
    env.gap();
    if !crate::confirm::go_ahead(env) {
        return Err(Failure::refused("not confirmed"));
    }
    Ok(())
}

/// The refusal of a board whose identity is not the record's.
fn not_this_board(p: &FlashPlan, spec: &RestoreSpec, what: String) -> Failure {
    Failure::refused(
        Message::error(format!(
            "{} is not the board {} was read from: {what}",
            p.name(),
            spec.bin.display()
        ))
        .help("restore the backup of this board, or select the board it was read from"),
    )
}

/// Before the reset on USB or a UART: the chip id's hash a board running
/// Kiseki reports against the record's (when both are known), and on USB
/// the serial number of the running firmware against the record's when it
/// is the same firmware (the same `VID:PID`).
pub(crate) fn check_before(
    p: &FlashPlan,
    uid_hash: Option<u64>,
    usb_id: Option<&str>,
    serial: Option<&str>,
) -> Result<(), Failure> {
    let Some(spec) = &p.request.restore else {
        return Ok(());
    };
    if let (Some(want), Some(got)) = (spec.record.uid_hash, uid_hash)
        && want != got
    {
        return Err(not_this_board(
            p,
            spec,
            format!("its chip id's hash is {got:#018x}, the record's {want:#018x}"),
        ));
    }
    if let LinkRec::Usb {
        usb_id: Some(rid),
        serial: Some(rs),
        ..
    } = &spec.record.link
        && usb_id == Some(rid.as_str())
        && let Some(s) = serial
        && s != rs
    {
        return Err(not_this_board(
            p,
            spec,
            format!("its USB serial number as {rid} is {s}, the record's {rs}"),
        ));
    }
    Ok(())
}

/// Before the reset on CAN: the Katapult UUID the board will answer under
/// (from its chip id, or `--katapult-uuid`) against the record's.
pub(crate) fn check_uuid(p: &FlashPlan, uuid: &[u8; 6]) -> Result<(), Failure> {
    let Some(spec) = &p.request.restore else {
        return Ok(());
    };
    let got = crate::flow::hex(uuid);
    match &spec.record.link {
        LinkRec::Can { katapult_uuid, .. } if *katapult_uuid != got => Err(not_this_board(
            p,
            spec,
            format!("its Katapult CAN UUID is {got}, the record's {katapult_uuid}"),
        )),
        _ => Ok(()),
    }
}

/// After CONNECT and its checks: Katapult's block size and application
/// start against the record's, and the Katapult device's identity (USB
/// serial number, CAN UUID) against the record's where both are known.
/// `Err`: why not (the caller sends COMPLETE, nothing written); so is a
/// record of another board id or device name when nothing of the board's
/// identity matched the record. `Ok(Some(why))`: nothing matched, board id
/// and device name agree: the identity is unchecked
/// ([`unchecked_identity`], asked by the caller).
pub(crate) fn check_session(
    p: &FlashPlan,
    info: &ConnectInfo,
    origin: &Origin,
) -> Result<Option<String>, String> {
    let Some(spec) = &p.request.restore else {
        return Ok(None);
    };
    check_session_fields(spec, info, origin)?;
    // A record with nothing to compare was decided by `check_plan`.
    if !identity_datum(&spec.record) || matched(&spec.record, origin) {
        return Ok(None);
    }
    let file = spec.bin.display();
    let diffs = differences(p, &spec.record);
    if !diffs.is_empty() {
        return Err(format!(
            "{file} was {}, and no serial number, Katapult UUID or chip id's hash of this board matched its record: \
             a backup of another board or device is not restored unchecked",
            diffs.join(" and ")
        ));
    }
    Ok(Some(
        "no serial number, Katapult UUID or chip id's hash of this board could be compared with its record".into(),
    ))
}

/// Whether something of the board's identity was compared with the record
/// and was equal (a difference is refused before this is asked).
fn matched(r: &BackupRecord, origin: &Origin) -> bool {
    let both = |a: &Option<String>, b: &Option<String>| a.is_some() && a == b;
    let uid = r.uid_hash.is_some() && r.uid_hash == origin.uid_hash;
    uid || match (&origin.link, &r.link) {
        (
            LinkRec::Usb {
                usb_id: gi,
                serial: gs,
                katapult_serial: gk,
                ..
            },
            LinkRec::Usb {
                usb_id: ri,
                serial: rs,
                katapult_serial: rk,
                ..
            },
        ) => both(gk, rk) || (both(gi, ri) && both(gs, rs)),
        (
            LinkRec::Can {
                katapult_uuid: g, ..
            },
            LinkRec::Can {
                katapult_uuid: w, ..
            },
        ) => g == w,
        _ => false,
    }
}

/// [`check_session`]'s comparisons of what both sides know.
fn check_session_fields(
    spec: &RestoreSpec,
    info: &ConnectInfo,
    origin: &Origin,
) -> Result<(), String> {
    let r = &spec.record;
    let file = spec.bin.display();
    if info.block_size != r.katapult.block_size {
        return Err(format!(
            "Katapult's block size is {} bytes, {file} was read in blocks of {}: another Katapult build",
            info.block_size, r.katapult.block_size
        ));
    }
    if info.app_start != r.katapult.app_start {
        return Err(format!(
            "Katapult's application starts at {:#010x}, {file} was read from {:#010x}",
            info.app_start, r.katapult.app_start
        ));
    }
    match (&origin.link, &r.link) {
        (
            LinkRec::Usb {
                katapult_serial: Some(got),
                ..
            },
            LinkRec::Usb {
                katapult_serial: Some(want),
                ..
            },
        ) if got != want => Err(format!(
            "Katapult's USB serial number is {got}, the record's {want}: not the board {file} was read from"
        )),
        (
            LinkRec::Can {
                katapult_uuid: got, ..
            },
            LinkRec::Can {
                katapult_uuid: want,
                ..
            },
        ) if got != want => Err(format!(
            "Katapult's CAN UUID is {got}, the record's {want}: not the board {file} was read from"
        )),
        _ => Ok(()),
    }
}

/// What the come-back check of a restore expects: what the record says
/// ran (its `ran`, and on USB its `VID:PID` and serial number), in place of
/// what the board ran before the restore.
pub(crate) fn expected(p: &FlashPlan, origin: &Origin) -> Origin {
    let Some(spec) = &p.request.restore else {
        return origin.clone();
    };
    let mut o = origin.clone();
    o.ran = spec.record.ran.clone();
    o.uid_hash = spec.record.uid_hash;
    if let (
        LinkRec::Usb { usb_id, serial, .. },
        LinkRec::Usb {
            usb_id: rid,
            serial: rs,
            ..
        },
    ) = (&mut o.link, &spec.record.link)
    {
        usb_id.clone_from(rid);
        serial.clone_from(rs);
    }
    o
}

/// [`expected`]'s `ran` alone.
pub(crate) fn expected_ran(p: &FlashPlan, ran: &Ran) -> Ran {
    p.request
        .restore
        .as_ref()
        .map_or_else(|| ran.clone(), |s| s.record.ran.clone())
}

/// What the record says ran, for messages.
pub(crate) fn ran_text(r: &Ran) -> String {
    match r {
        Ran::Kiseki { device_id, .. } => format!("Kiseki `{device_id}`"),
        Ran::Klipper { version, .. } => format!(
            "Klipper{}",
            version
                .as_deref()
                .map(|v| format!(" {v}"))
                .unwrap_or_default()
        ),
        Ran::Other { .. } => "another firmware".into(),
        Ran::Unknown { .. } => "what it held while waiting in Katapult".into(),
    }
}

/// The notice before the reset: what is about to be written.
pub(crate) fn purpose(spec: &RestoreSpec) -> String {
    format!(
        "to restore {} ({} bytes, {}, taken {})",
        spec.bin.display(),
        spec.data.len(),
        ran_text(&spec.record.ran),
        spec.record.taken
    )
}

/// The `--dry-run` text of a restore.
pub(crate) fn describe(p: &FlashPlan, spec: &RestoreSpec) -> String {
    let t = &p.target;
    let r = &spec.record;
    let mut s = String::new();
    let mut line = |l: String| {
        s.push_str(&l);
        s.push('\n');
    };
    line(format!("restore plan for {}:", p.name()));
    line(format!(
        "  file          {} and {}: {} bytes, sha256 {} (checked), {}, read {} from board {} ({})",
        spec.bin.display(),
        spec.record_file.display(),
        spec.data.len(),
        r.sha256,
        ran_text(&r.ran),
        r.taken,
        r.board,
        r.chip
    ));
    line(format!(
        "  method        katapult over {} ({})",
        link_word(t.link),
        p.why
    ));
    line("  find          as a flash: the Kiseki device asked into Katapult, a waiting Katapult named by --port or \
          --katapult-uuid, a board running other firmware reset into it; the flash's state checks and confirmations"
        .into());
    if !identity_datum(r) {
        line(format!(
            "  identity      NOT checked: the record holds no serial number, Katapult UUID or chip id's hash to compare \
             over {}; asked on a terminal (--yes --accept-unknown-state without one), and a record of another board id \
             or device is refused",
            link_word(link_class(&r.link))
        ));
    }
    line(format!(
        "  identity      before the reset: the chip id's hash of a board running Kiseki{}; after CONNECT: block size {} \
         and application start {:#010x}{}; with another board id or device name, written only if one of these matched",
        match &r.link {
            LinkRec::Can { katapult_uuid, .. } =>
                format!(", the Katapult CAN UUID {katapult_uuid}"),
            LinkRec::Usb {
                serial: Some(s), ..
            } => format!(", the USB serial number {s} of the same firmware"),
            _ => String::new(),
        },
        r.katapult.block_size,
        r.katapult.app_start,
        match &r.link {
            LinkRec::Usb {
                katapult_serial: Some(k),
                ..
            } => format!(", Katapult's USB serial number {k}"),
            _ => String::new(),
        }
    ));
    let blocks = spec.data.len() / (r.katapult.block_size.max(1) as usize);
    line(format!(
        "  write         every block from {:#010x} to {:#010x} ({blocks} blocks, all-0xFF ones too), each read back, \
         sha256 of the read-back against the record, then COMPLETE; flash past it is left as it is",
        t.app_start,
        t.app_start as usize + spec.data.len()
    ));
    line(format!(
        "  come back     {}",
        match &r.ran {
            Ran::Kiseki { .. } => "the Kiseki image under its id, build hash and image id".to_string(),
            _ => "another firmware: on USB a device other than Katapult on the same USB path (the recorded serial \
                  number), asked Klipper's identify; on CAN the UUID answering as another firmware; on a UART \
                  Katapult gone and Klipper's identify answering"
                .to_string(),
        }
    ));
    line("  nothing is touched by --dry-run".into());
    s
}

/// The end of a restore: the come-back check's result `r` said as the
/// restore's success, or its failure with what is on the board.
pub(crate) fn finish(
    spec: &RestoreSpec,
    name: &str,
    r: Result<String, Failure>,
) -> Result<String, Failure> {
    match r {
        Ok(line) => Ok(format!("Restored {} to {name}. {line}", spec.bin.display())),
        Err(mut f) => {
            *f.message = (*f.message).clone().detail(format!(
                "{} was written and read back (its sha256 matched the record) before COMPLETE",
                spec.bin.display()
            ));
            Err(f)
        }
    }
}

/// Run a restore: refused before anything is touched unless the plan has
/// [`crate::Request::restore`] set; then the flash's selection, entry and
/// confirmations, the write of every block with the full read-back, and the
/// come-back check of what the record says ran.
pub fn restore(p: &FlashPlan, env: &mut dyn Env) -> Result<String, Failure> {
    if p.request.restore.is_none() {
        return Err(Failure::refused("not a restore plan"));
    }
    crate::flow::run(p, env, false)
}

#[cfg(test)]
mod tests {
    use super::pair_of;
    use std::path::{Path, PathBuf};

    /// Either file names the pair; anything else is refused.
    #[test]
    fn either_file_names_the_pair() {
        let want = (PathBuf::from("d/x.bin"), PathBuf::from("d/x.backup.kdl"));
        assert_eq!(pair_of(Path::new("d/x.bin")).unwrap(), want);
        assert_eq!(pair_of(Path::new("d/x.backup.kdl")).unwrap(), want);
        for bad in ["d/x.kdl", "d/.bin", "d/x", "d/.backup.kdl"] {
            assert!(pair_of(Path::new(bad)).is_err(), "{bad}");
        }
    }
}
