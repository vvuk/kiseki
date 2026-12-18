// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `probe-rs` method: its command lines and the probe list.
//!
//! probe-rs runs as a separate program (proposal section 6). `download`
//! writes only the ELF's sections (a bootloader below the application
//! offset is kept) and `--verify` reads them back; `reset` starts the new
//! image.

use crate::env::ExtCommand;
use std::path::Path;

/// The program name, found on `PATH`.
pub const PROGRAM: &str = "probe-rs";

/// `probe-rs list`.
pub fn list_command() -> ExtCommand {
    ExtCommand::new(PROGRAM, ["list"])
}

/// The probe and target options every probe-rs call of a run carries
/// after `list`: the chip, the one probe chosen from `list` (its full
/// `VID:PID[:SERIAL]`, so a probe plugged in later cannot be picked
/// instead) and `--non-interactive` (probe-rs never asks which probe;
/// probe-rs 0.31 `read`, `download` and `reset` take both, `list` neither).
fn target_args(sub: &str, chip: &str, probe: &str) -> Vec<String> {
    vec![
        sub.into(),
        "--chip".into(),
        chip.into(),
        "--probe".into(),
        probe.into(),
        "--non-interactive".into(),
    ]
}

/// `probe-rs download --chip C --probe P --non-interactive --verify ELF`.
pub fn download_command(chip: &str, probe: &str, elf: &Path) -> ExtCommand {
    let mut args = target_args("download", chip, probe);
    args.push("--verify".into());
    args.push(elf.display().to_string());
    ExtCommand::new(PROGRAM, args)
}

/// `probe-rs run --chip C --probe P --non-interactive --preverify ELF`
/// (`debug-run`, after [`download_command`] wrote the image): read it back
/// (no second write when it matches), reset and stream the defmt log until
/// stopped. `no_catch_reset`: a board behind a bootloader hands over to the
/// application with a second reset, which probe-rs's reset vector catch
/// would halt at; `--no-catch-reset` lets it through.
pub fn run_command(chip: &str, probe: &str, elf: &Path, no_catch_reset: bool) -> ExtCommand {
    let mut args = target_args("run", chip, probe);
    if no_catch_reset {
        args.push("--no-catch-reset".into());
    }
    // after `download --verify` wrote it: read back, no second write
    args.push("--preverify".into());
    args.push(elf.display().to_string());
    ExtCommand::new(PROGRAM, args)
}

/// `probe-rs reset --chip C --probe P --non-interactive`.
pub fn reset_command(chip: &str, probe: &str) -> ExtCommand {
    ExtCommand::new(PROGRAM, target_args("reset", chip, probe))
}

/// `probe-rs read --chip C --probe P --non-interactive b32 ADDR 3`: the
/// chip's 96-bit unique ID as three 32-bit words. probe-rs attaches without
/// a reset (no `--connect-under-reset`) and resumes the core when it ends;
/// whether it halts the core for the read is not stated by its help, so the
/// flash step treats it as a possible halt of a few milliseconds (outputs
/// frozen, nothing reset) and runs it only after the state check passed.
pub fn read_uid_command(chip: &str, probe: &str, addr: u32) -> ExtCommand {
    let mut args = target_args("read", chip, probe);
    args.extend(["b32".into(), format!("{addr:#010x}"), "3".into()]);
    ExtCommand::new(PROGRAM, args)
}

/// The 12 UID bytes (memory order) from `probe-rs read b32 ... 3` output:
/// the last line with exactly three 8-digit hex words, each little-endian
/// in memory. `None` if no such line.
pub fn parse_uid_words(out: &str) -> Option<[u8; 12]> {
    out.lines().rev().find_map(|l| {
        let w: Vec<&str> = l.split_whitespace().collect();
        if w.len() != 3 || !w.iter().all(|x| x.len() == 8) {
            return None;
        }
        let mut b = [0u8; 12];
        for (i, x) in w.iter().enumerate() {
            let v = u32::from_str_radix(x, 16).ok()?;
            b.get_mut(4 * i..4 * i + 4)?
                .copy_from_slice(&v.to_le_bytes());
        }
        Some(b)
    })
}

/// One probe in `probe-rs list`'s output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeEntry {
    /// The line as printed.
    pub line: String,
    /// `vid:pid[:serial]` (lower-case hex ids), if the line carries them.
    pub selector: Option<String>,
}

/// The probes in `probe-rs list`'s output: one per line that starts with
/// `[N]:`. Two spellings of the ids are understood: `-- 1366:0101:SERIAL`
/// and `(VID: 1366, PID: 0101, Serial: SERIAL, ...)`.
pub fn parse_list(out: &str) -> Vec<ProbeEntry> {
    out.lines()
        .map(str::trim)
        .filter(|l| {
            l.strip_prefix('[')
                .and_then(|r| r.split_once("]:"))
                .is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(|l| ProbeEntry {
            line: l.to_string(),
            selector: selector_of(l),
        })
        .collect()
}

fn selector_of(l: &str) -> Option<String> {
    let hex4 = |s: &str| s.len() == 4 && s.bytes().all(|b| b.is_ascii_hexdigit());
    if let Some((_, rest)) = l.split_once("VID: ") {
        let vid = rest.get(..4)?;
        let pid = rest.split_once("PID: ")?.1.get(..4)?;
        if !(hex4(vid) && hex4(pid)) {
            return None;
        }
        let serial = rest
            .split_once("Serial: ")
            .map(|(_, s)| s.split([',', ')']).next().unwrap_or("").trim().to_string())
            .filter(|s| !s.is_empty());
        return Some(join(vid, pid, serial.as_deref()));
    }
    let (_, rest) = l.split_once("-- ")?;
    let tok = rest.split_whitespace().next()?;
    let mut parts = tok.splitn(3, ':');
    let (vid, pid) = (parts.next()?, parts.next()?);
    if !(hex4(vid) && hex4(pid)) {
        return None;
    }
    Some(join(vid, pid, parts.next().filter(|s| !s.is_empty())))
}

fn join(vid: &str, pid: &str, serial: Option<&str>) -> String {
    let mut s = format!("{}:{}", vid.to_ascii_lowercase(), pid.to_ascii_lowercase());
    if let Some(sn) = serial {
        s.push(':');
        s.push_str(sn);
    }
    s
}

/// Whether the user's `--probe VID:PID[:SERIAL]` names this entry (ids
/// case-insensitive, the serial exact when given).
pub fn matches(want: &str, e: &ProbeEntry) -> bool {
    let Some(sel) = &e.selector else { return false };
    let mut w = want.splitn(3, ':');
    let mut s = sel.splitn(3, ':');
    for _ in 0..2 {
        match (w.next(), s.next()) {
            (Some(a), Some(b)) if a.eq_ignore_ascii_case(b) => {}
            _ => return false,
        }
    }
    match w.next() {
        None => true,
        Some(sn) => s.next() == Some(sn),
    }
}

/// Whether a `--probe` value is well formed.
pub fn valid_selector(s: &str) -> bool {
    let mut p = s.splitn(3, ':');
    let hex4 = |s: Option<&str>| {
        s.is_some_and(|s| s.len() == 4 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    hex4(p.next()) && hex4(p.next()) && p.next().is_none_or(|sn| !sn.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_list_spellings_parse() {
        let out = "The following debug probes were found:\n\
                   [0]: J-Link (J-Link) -- 1366:0101:000801234567 (J-Link)\n\
                   [1]: STLink V2 (VID: 0483, PID: 3748, Serial: 55FF6B06, StLink)\n";
        let p = parse_list(out);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].selector.as_deref(), Some("1366:0101:000801234567"));
        assert_eq!(p[1].selector.as_deref(), Some("0483:3748:55FF6B06"));
        assert!(matches("1366:0101", &p[0]));
        assert!(matches("1366:0101:000801234567", &p[0]));
        assert!(!matches("1366:0101:1", &p[0]));
        assert!(!matches("0483:3748", &p[0]));
        assert!(parse_list("No debug probes were found.\n").is_empty());
    }

    #[test]
    fn run_command_catch_reset_flag() {
        let elf = Path::new("/x/fw.elf");
        assert_eq!(
            run_command("STM32F407VE", "1366:0101:12", elf, false).render(),
            "probe-rs run --chip STM32F407VE --probe 1366:0101:12 --non-interactive --preverify /x/fw.elf"
        );
        assert_eq!(
            run_command("STM32F407VE", "1366:0101:12", elf, true).render(),
            "probe-rs run --chip STM32F407VE --probe 1366:0101:12 --non-interactive --no-catch-reset --preverify /x/fw.elf"
        );
    }

    #[test]
    fn commands_and_selectors() {
        let d = download_command("STM32G0B1RE", "1366:0101:12", Path::new("/x/fw.elf"));
        assert_eq!(
            d.render(),
            "probe-rs download --chip STM32G0B1RE --probe 1366:0101:12 --non-interactive --verify /x/fw.elf"
        );
        assert_eq!(
            reset_command("STM32G0B1RE", "1366:0101:12").render(),
            "probe-rs reset --chip STM32G0B1RE --probe 1366:0101:12 --non-interactive"
        );
        assert_eq!(
            read_uid_command("STM32G0B1RE", "1366:0101:12", 0x1FFF_7590).render(),
            "probe-rs read --chip STM32G0B1RE --probe 1366:0101:12 --non-interactive b32 0x1fff7590 3"
        );
        assert_eq!(
            parse_uid_words("05040302 09080706 0d0c0b0a\n"),
            Some([2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13])
        );
        assert_eq!(parse_uid_words("Error: no probe\n"), None);
        assert_eq!(parse_uid_words("05040302 09080706\n"), None);
        assert!(valid_selector("1366:0101"));
        assert!(valid_selector("1366:0101:abc"));
        assert!(!valid_selector("1366"));
        assert!(!valid_selector("1366:01x1"));
        assert!(!valid_selector("1366:0101:"));
    }
}
