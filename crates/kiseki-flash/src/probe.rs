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

fn with_probe(mut args: Vec<String>, probe: Option<&str>) -> Vec<String> {
    if let Some(p) = probe {
        args.push("--probe".into());
        args.push(p.into());
    }
    args
}

/// `probe-rs download --verify --chip C [--probe P] ELF`.
pub fn download_command(chip: &str, probe: Option<&str>, elf: &Path) -> ExtCommand {
    let mut args = with_probe(
        vec![
            "download".into(),
            "--verify".into(),
            "--chip".into(),
            chip.into(),
        ],
        probe,
    );
    args.push(elf.display().to_string());
    ExtCommand::new(PROGRAM, args)
}

/// `probe-rs reset --chip C [--probe P]`.
pub fn reset_command(chip: &str, probe: Option<&str>) -> ExtCommand {
    ExtCommand::new(
        PROGRAM,
        with_probe(vec!["reset".into(), "--chip".into(), chip.into()], probe),
    )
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
    fn commands_and_selectors() {
        let d = download_command("STM32G0B1RE", Some("1366:0101"), Path::new("/x/fw.elf"));
        assert_eq!(
            d.render(),
            "probe-rs download --verify --chip STM32G0B1RE --probe 1366:0101 /x/fw.elf"
        );
        assert_eq!(
            reset_command("STM32G0B1RE", None).render(),
            "probe-rs reset --chip STM32G0B1RE"
        );
        assert!(valid_selector("1366:0101"));
        assert!(valid_selector("1366:0101:abc"));
        assert!(!valid_selector("1366"));
        assert!(!valid_selector("1366:01x1"));
        assert!(!valid_selector("1366:0101:"));
    }
}
