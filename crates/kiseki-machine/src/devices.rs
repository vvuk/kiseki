// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Finding a printer's devices by device id: USB under
//! `/dev/serial/by-id` (the device id is the USB serial number), CAN by
//! discovery at every start (`kiseki_host::can_discovery`).

use crate::MachineError;
use kiseki_config::{PrinterConfig, Transport};
use kiseki_host::can_discovery::{BusScan, DiscoveryOptions, bring_up};
use kiseki_link::BlockingLink;
use kiseki_link::mem::BlockingCanIo;
use kiseki_time::Clock;
use std::path::{Path, PathBuf};

// The by-id directory, the udev name rule and the one mapping from a by-id
// name to a device id live with the ownership locks, which map a serial
// node to its USB identity by the same rule.
pub use kiseki_link::owner::{USB_BY_ID_DIR, USB_NAME_PREFIX, USB_NAME_SUFFIX, usb_id_of};

/// Every Kiseki USB device in `dir`: (device id, path), sorted by id. A
/// missing directory is an empty list (udev creates it only while some
/// USB serial device is present); any other error (permissions) is
/// returned. A dangling link (the board just left, or a stale `-if00`
/// beside the `-if01` of the same board reflashed with a bridge image) is
/// not a device.
pub fn try_list_usb_in(dir: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("cannot read {}: {e}", dir.display())),
    };
    let mut v = Vec::new();
    for e in rd {
        let e = e.map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
        if let Ok(name) = e.file_name().into_string()
            && let Some(id) = usb_id_of(&name)
            && std::fs::metadata(e.path()).is_ok()
        {
            v.push((id.to_string(), e.path()));
        }
    }
    v.sort();
    Ok(v)
}

/// What the host reports when a configured device is missing but a device
/// with its `previous-id` is present (user decision 2026-12-01: the host never
/// connects to or uses a device found under a previous id). An error: the
/// whole message of the `MachineError::PreviousId` it is carried by, for every
/// link kind and for the bring-up check.
pub fn previous_id_error(device: &str, id: &str, previous: &str) -> String {
    format!(
        "ERROR: a device with the previous id `{previous}` is present, and device `{device}` is `{id}` now: \
         this board has old firmware. Rebuild and flash the firmware for this device \
         (`cargo fw build --config <printer config> --device {device}`)"
    )
}

/// The error of an image that does not match the config (`MachineError::BoardMismatch`),
/// styled like [`previous_id_error`]: what differs, then how to fix it.
pub fn board_mismatch_error(device: &str, why: &str) -> String {
    format!(
        "ERROR: device `{device}` must be reflashed: it runs firmware that was not built for this config: {why}. \
         Rebuild and flash the firmware for this device \
         (`cargo fw build --config <printer config> --device {device}`)"
    )
}

/// The warning of a bring-up that went on with an image not built for the
/// config (`--allow-firmware-mismatch`): the one line the CLI prints.
pub fn firmware_mismatch_warning(device: &str, got: u64, expected: u64, why: &str) -> String {
    format!(
        "WARNING: device `{device}` runs firmware that was NOT built for this config (reports \
         build hash {got:#018x}, the config implies {expected:#018x}: {why}); continuing because \
         --allow-firmware-mismatch was given. The image may not have the options this config \
         relies on; every other check stays in force",
    )
}

/// The board ids a decoded board-name hash is looked up among
/// (`kiseki_board::build_word`): the board files in the directories of the
/// config's own board files.
pub fn known_boards(cfg: &PrinterConfig) -> Vec<String> {
    let mut dirs: Vec<PathBuf> = cfg
        .devices
        .iter()
        .filter_map(|d| d.board_file.parent().map(Path::to_path_buf))
        .collect();
    dirs.sort();
    dirs.dedup();
    kiseki_board::build_word::known_board_ids(&dirs)
}

/// What differs between the hash a device reports and the build its config
/// expects: the decoded must-match word (CPU, flash size or boot2,
/// bootloader, board, link kind; `kiseki_board::build_word`), or that only
/// the config hash differs (a hash cannot say which option). `known`: board
/// ids to look the device's board-name hash up among ([`known_boards`]).
pub fn board_mismatch_why(
    b: &kiseki_config::firmware_options::ExpectedBuild,
    got: u64,
    board: &str,
    file: &str,
    link: &str,
    known: &[String],
) -> String {
    if let Some(e) = &b.error {
        return format!(
            "the config cannot be built as firmware, so no image can match it ({e}); fix the config first"
        );
    }
    let asks = if b.derived {
        let t: Vec<&str> = b.options.lines().collect();
        if t.is_empty() {
            "no firmware options".to_string()
        } else {
            format!("the config asks for {}", t.join(", "))
        }
    } else {
        "the config asks for no firmware".to_string()
    };
    if got == b.no_options && b.derived {
        format!(
            "its image was built with no firmware options (an older hand build in `fw/`; \
             `cargo fw` always states some), and {asks}"
        )
    } else if got == b.base {
        "its image predates build-option checking (it reports only the board and the link): \
         flash it once with an image built by `cargo fw`"
            .to_string()
    } else {
        let decoded = kiseki_board::build_word::explain(
            b.hash,
            "the config's build is",
            Some(board),
            got,
            "the device runs",
            known,
        );
        format!(
            "{decoded}. Its build hash {got:#018x} is not the {:#018x} that board `{board}` ({file}) \
             with link `{link}` and the config's firmware options gives ({asks})",
            b.hash
        )
    }
}

/// The path of the Kiseki USB device with id `id` in `dir`.
pub fn find_usb_in(dir: &Path, id: &str) -> Result<PathBuf, String> {
    match usb_lookup(dir, id, None) {
        Ok(p) => Ok(p),
        Err(Lookup::Plain(m)) => Err(m),
        Err(Lookup::Previous(p)) => Err(format!("previous id `{p}`")),
    }
}

/// Why a by-id lookup failed.
enum Lookup {
    Plain(String),
    /// The configured previous id is present.
    Previous(String),
}

/// [`find_usb_in`] for the configured device `device`: `previous` is its
/// `previous-id`; when `id` is absent and the previous id is present, the
/// error is [`MachineError::PreviousId`] (not a generic not-found).
pub fn find_usb_for(
    dir: &Path,
    device: &str,
    id: &str,
    previous: Option<&str>,
) -> Result<PathBuf, MachineError> {
    usb_lookup(dir, id, previous).map_err(|e| match e {
        Lookup::Plain(msg) => MachineError::Open {
            device: device.into(),
            link: format!("USB device `{id}`"),
            msg,
        },
        Lookup::Previous(p) => MachineError::PreviousId {
            device: device.into(),
            link: format!("USB device `{id}`"),
            expected: id.into(),
            got: p,
        },
    })
}

fn usb_lookup(dir: &Path, id: &str, previous: Option<&str>) -> Result<PathBuf, Lookup> {
    let all = try_list_usb_in(dir).map_err(Lookup::Plain)?;
    let hits: Vec<&PathBuf> = all
        .iter()
        .filter(|(i, _)| i == id)
        .map(|(_, p)| p)
        .collect();
    match hits.as_slice() {
        [p] => Ok((*p).clone()),
        [] => {
            let found: Vec<&str> = all.iter().map(|(i, _)| i.as_str()).collect();
            if let Some(p) = previous.filter(|p| all.iter().any(|(i, _)| i == p)) {
                return Err(Lookup::Previous(p.into()));
            }
            Err(Lookup::Plain(format!(
                "no Kiseki USB device with id `{id}` in {} (found: {}); is it plugged in and flashed?",
                dir.display(),
                if found.is_empty() {
                    "none".into()
                } else {
                    found.join(", ")
                }
            )))
        }
        _ => Err(Lookup::Plain(format!(
            "{} USB devices have id `{id}`",
            hits.len()
        ))),
    }
}

/// A configured device expected on a bus: (device index, name, id).
pub type Wanted<'a> = (usize, &'a str, &'a str);

/// Per configured device (index) its node id, and notes.
pub type Resolved = (Vec<(usize, u8)>, Vec<String>);

/// Per configured device (index) its node link, and notes.
pub type OpenedBus<L> = (Vec<(usize, L)>, Vec<String>);

/// `(device index, previous-id)` of the configured devices on CAN interface
/// `interface` that have one.
pub fn can_previous<'a>(cfg: &'a PrinterConfig, interface: &str) -> Vec<(usize, &'a str)> {
    cfg.devices
        .iter()
        .enumerate()
        .filter_map(|(i, d)| match (&d.link.transport, &d.link.previous_id) {
            (Transport::Can { interface: f, .. }, Some(p)) if f == interface => {
                Some((i, p.as_str()))
            }
            _ => None,
        })
        .collect()
}

/// The configured devices on CAN interface `interface`.
pub fn can_wanted<'a>(cfg: &'a PrinterConfig, interface: &str) -> Vec<Wanted<'a>> {
    cfg.devices
        .iter()
        .enumerate()
        .filter_map(|(i, d)| match &d.link.transport {
            Transport::Can {
                interface: f, id, ..
            } if f == interface => Some((i, d.name.as_str(), id.as_str())),
            _ => None,
        })
        .collect()
}

/// The longest host-loss timeout of the devices of `cfg` on CAN interface
/// `interface` (the default for a device that does not set one; a timeout
/// `off` does not count: those devices never time out). `None`: no device
/// of `cfg` is on the interface.
pub fn longest_host_loss(cfg: &PrinterConfig, interface: &str) -> Option<std::time::Duration> {
    let mut longest: Option<std::time::Duration> = None;
    for d in &cfg.devices {
        if let Transport::Can { interface: f, .. } = &d.link.transport
            && f == interface
        {
            let ms = match d.host_loss_timeout {
                kiseki_config::HostLossTimeout::Millis(ms) => ms,
                kiseki_config::HostLossTimeout::Off => 0,
            };
            let t = std::time::Duration::from_millis(u64::from(ms));
            longest = Some(longest.map_or(t, |l| l.max(t)));
        }
    }
    longest
}

/// The longest host-loss timeout of the UART devices of `cfg` (as
/// [`longest_host_loss`] for a CAN interface). `None`: no UART device.
pub fn longest_uart_host_loss(cfg: &PrinterConfig) -> Option<std::time::Duration> {
    cfg.devices
        .iter()
        .filter(|d| d.link.kind == kiseki_config::LinkClass::Uart)
        .map(|d| {
            std::time::Duration::from_millis(u64::from(match d.host_loss_timeout {
                kiseki_config::HostLossTimeout::Millis(ms) => ms,
                kiseki_config::HostLossTimeout::Off => 0,
            }))
        })
        .max()
}

/// How long a new host stays silent on the ports of `cfg`'s UART devices
/// before its first request: the longest host-loss timeout they may be
/// running (the previous session's config's, `previous`, if known; this
/// config's; at least the default) plus 2 s, as the CAN bring-up's busy
/// wait. A UART has no session signal: only this silence ends an old
/// session (a daemon that crashed, was killed or reloaded) on the device
/// (fw-core's host-loss timer: motion halted, drivers released, heaters
/// off, `HostLost`) before the new one starts. `None`: no UART device.
pub fn uart_quiet_period(
    cfg: &PrinterConfig,
    previous: Option<std::time::Duration>,
) -> Option<std::time::Duration> {
    let default =
        std::time::Duration::from_millis(u64::from(kiseki_proto::HOST_TIMEOUT_DEFAULT_MS));
    let longest = longest_uart_host_loss(cfg)?;
    Some(longest.max(previous.unwrap_or_default()).max(default) + std::time::Duration::from_secs(2))
}

/// Wait [`uart_quiet_period`] with the UART devices' ports open and
/// nothing sent, saying so through `progress`. Returns the time waited
/// (zero without a UART device). A device whose host-loss timeout is
/// `off` never ends its old session; the wait cannot help there.
pub fn wait_out_uart_hosts(
    cfg: &PrinterConfig,
    previous: Option<std::time::Duration>,
    clock: &kiseki_time::Clock,
    progress: Option<&kiseki_host::can_discovery::Progress>,
) -> std::time::Duration {
    let Some(quiet) = uart_quiet_period(cfg, previous) else {
        return std::time::Duration::ZERO;
    };
    if let Some(p) = progress {
        let names: Vec<&str> = cfg
            .devices
            .iter()
            .filter(|d| d.link.kind == kiseki_config::LinkClass::Uart)
            .map(|d| d.name.as_str())
            .collect();
        (p.0)(&format!(
            "UART device `{}`: silent for {:.0} s first, so that a previous host's session ends on it (its host-loss timeout) before this one starts",
            names.join("`, `"),
            quiet.as_secs_f64()
        ));
    }
    clock.sleep(quiet);
    quiet
}

/// Discovery options for CAN interface `interface`: timeouts for the bus
/// bit rate the config gives (`bitrate=`), and a busy wait covering the
/// longest host-loss timeout the devices may be running plus 2 s (a fresh
/// host started while an old one's devices still count it alive waits for
/// that; with a timeout `off` they never stop refusing: force needed).
/// The devices run the timeout the previous session set, which may not be
/// the config's: `previous` is the longest of the previous session's
/// config (a reload, a reconnect), if known; the longer one bounds the
/// wait.
pub fn discovery_options(
    cfg: &PrinterConfig,
    interface: &str,
    previous: Option<std::time::Duration>,
) -> DiscoveryOptions {
    let mut bitrate = kiseki_config::DEFAULT_CAN_BITRATE;
    for d in &cfg.devices {
        if let Transport::Can {
            interface: f,
            bitrate: b,
            ..
        } = &d.link.transport
            && f == interface
        {
            bitrate = *b;
        }
    }
    let default =
        std::time::Duration::from_millis(u64::from(kiseki_proto::HOST_TIMEOUT_DEFAULT_MS));
    let longest = longest_host_loss(cfg, interface)
        .unwrap_or(default)
        .max(previous.unwrap_or_default())
        .max(default);
    DiscoveryOptions {
        busy_wait: longest + std::time::Duration::from_secs(2),
        ..DiscoveryOptions::for_bitrate(bitrate, kiseki_host::can_discovery::DEVICE_LATENCY)
    }
}

/// Match a bus scan against the configured devices of `interface`:
/// per configured device (in config order) its node id, plus notes
/// (devices not in the config, scan warnings).
pub fn resolve_can(
    want: &[Wanted<'_>],
    previous: &[(usize, &str)],
    interface: &str,
    s: &BusScan,
) -> Result<Resolved, MachineError> {
    let mut notes: Vec<String> = s
        .warnings
        .iter()
        .map(|w| format!("{interface}: {w}"))
        .collect();
    if !s.collisions.is_empty() {
        // Two devices with one key (identical UIDs: clones, or a hash
        // coincidence) would share a node id and corrupt the bus.
        return Err(MachineError::Open {
            device: want.iter().map(|w| w.1).collect::<Vec<_>>().join("`, `"),
            link: format!("CAN {interface}"),
            msg: format!(
                "{} discovery key(s) are held by more than one device ({}); these devices were not assigned a node id. \
                 Two boards with the same chip UID (clones) or the same `id=` on a chip without a usable UID: \
                 give them distinct ids, or remove one",
                s.collisions.len(),
                s.collisions
                    .iter()
                    .map(|k| format!("{k:012x}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        });
    }
    let mut out = Vec::new();
    for &(i, name, id) in want {
        match s.with_id(id).as_slice() {
            [d] => match d.node {
                Some(n) => out.push((i, n)),
                None => {
                    return Err(MachineError::Open {
                        device: name.into(),
                        link: format!("CAN {interface}"),
                        msg: format!("device `{id}` has no node id"),
                    });
                }
            },
            [] => {
                if let Some((_, p)) = previous
                    .iter()
                    .find(|(pi, p)| *pi == i && !s.with_id(p).is_empty())
                {
                    return Err(MachineError::PreviousId {
                        device: name.into(),
                        link: format!("CAN {interface}"),
                        expected: id.into(),
                        got: (*p).into(),
                    });
                }
                return Err(MachineError::Open {
                    device: name.into(),
                    link: format!("CAN {interface}"),
                    msg: format!(
                        "no device with id `{id}` on the bus (found: {}); is it powered, flashed and wired?",
                        s.id_list()
                    ),
                });
            }
            many => {
                return Err(MachineError::Open {
                    device: name.into(),
                    link: format!("CAN {interface}"),
                    msg: format!(
                        "{} devices on the bus have id `{id}`: give each a unique `id=` in the printer config and rebuild and flash it (`cargo fw build --config <printer config> --device <name>`){}",
                        many.len(),
                        kiseki_host::can_discovery::chip_suffix_twin_hint(id)
                    ),
                });
            }
        }
    }
    for d in &s.devices {
        match &d.identity {
            Ok(idn) if !want.iter().any(|w| w.2 == idn.device_id.as_str()) => notes.push(format!(
                "{interface}: device `{}` (node {}) is not in the config; ignored",
                idn.device_id,
                d.node.map_or("-".into(), |n| n.to_string())
            )),
            Err(e) => notes.push(format!(
                "{interface}: key {:012x} did not identify: {e}",
                d.key
            )),
            Ok(_) => {}
        }
    }
    Ok((out, notes))
}

/// Discover CAN interface `interface` through the host's endpoint `io`,
/// then open a node link for every wanted device on it with `open`
/// (the host's link on node `n`'s ids); `previous` holds the configured
/// devices' `previous-id`s ([`can_previous`]). Returns (device index, link) in
/// config order and notes.
#[allow(clippy::too_many_arguments)]
pub fn open_can_bus<IO, L, F>(
    want: &[Wanted<'_>],
    previous: &[(usize, &str)],
    interface: &str,
    io: &mut IO,
    clock: &Clock,
    opts: &DiscoveryOptions,
    force: bool,
    mut open: F,
) -> Result<OpenedBus<L>, MachineError>
where
    IO: BlockingCanIo,
    IO::Error: std::fmt::Debug,
    L: BlockingLink,
    L::Error: std::fmt::Debug,
    F: FnMut(u8) -> Result<L, String>,
{
    let names: Vec<&str> = want.iter().map(|w| w.1).collect();
    let first = names.join("`, `");
    let (s, mut kept) =
        bring_up(io, clock, opts, force, &mut open).map_err(|e| MachineError::Open {
            device: first.clone(),
            link: format!("CAN {interface}"),
            msg: match e {
                kiseki_host::HostError::BusInUse(m) => m,
                e => format!("discovery failed: {e}"),
            },
        })?;
    let (nodes, notes) = resolve_can(want, previous, interface, &s)?;
    let mut links = Vec::new();
    for (i, node) in nodes {
        let name = want.iter().find(|w| w.0 == i).map_or("", |w| w.1);
        let pos = kept.iter().position(|(n, _)| *n == node);
        let l = match pos {
            Some(p) => kept.swap_remove(p).1,
            None => open(node).map_err(|msg| MachineError::Open {
                device: name.into(),
                link: format!("CAN {interface} node {node}"),
                msg,
            })?,
        };
        links.push((i, l));
    }
    Ok((links, notes))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frozen: the firmware's USB serial string is the device id, so udev
    /// names the port `usb-Kiseki_Kiseki_device_<id>-if00`.
    #[test]
    fn frozen_usb_name_rule() {
        let name = format!("{USB_NAME_PREFIX}q0eysk1s87ex{USB_NAME_SUFFIX}");
        assert_eq!(name, "usb-Kiseki_Kiseki_device_q0eysk1s87ex-if00");
        assert_eq!(usb_id_of(&name), Some("q0eysk1s87ex"));
    }

    #[test]
    fn usb_names() {
        assert_eq!(
            usb_id_of("usb-Kiseki_Kiseki_device_q0eysk1s87ex-if00"),
            Some("q0eysk1s87ex")
        );
        assert_eq!(usb_id_of("usb-Kiseki_Kiseki_device_-if00"), None);
        assert_eq!(usb_id_of("usb-Other_thing_123-if00"), None);
        assert_eq!(usb_id_of("usb-Kiseki_Kiseki_device_abc-if02"), None);
        // A CAN bridge image's tty (gs_usb is interface 0).
        assert_eq!(
            usb_id_of("usb-Kiseki_Kiseki_device_trident-manta-if01"),
            Some("trident-manta")
        );
    }

    #[test]
    fn find_in_a_directory() {
        let dir = std::env::temp_dir().join(format!("kiseki-byid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for n in [
            "usb-Kiseki_Kiseki_device_main-if00",
            "usb-Kiseki_Kiseki_device_tool-2-if00",
            "usb-Kiseki_Kiseki_device_manta-if01",
            "usb-Vendor_Other_123-if00",
        ] {
            std::fs::write(dir.join(n), b"").unwrap();
        }
        // A stale link of the same board's plain image beside its bridge
        // image's tty: not a second device.
        std::os::unix::fs::symlink(
            "../../ttyACM9",
            dir.join("usb-Kiseki_Kiseki_device_manta-if00"),
        )
        .unwrap();
        let l = try_list_usb_in(&dir).unwrap();
        assert_eq!(
            l.iter().map(|(i, _)| i.as_str()).collect::<Vec<_>>(),
            ["main", "manta", "tool-2"]
        );
        assert_eq!(
            find_usb_in(&dir, "manta").unwrap(),
            dir.join("usb-Kiseki_Kiseki_device_manta-if01")
        );
        assert_eq!(
            find_usb_in(&dir, "tool-2").unwrap(),
            dir.join("usb-Kiseki_Kiseki_device_tool-2-if00")
        );
        // A configured device that is absent while one under its previous id is
        // present: the warning (and no connection).
        let e = find_usb_for(&dir, "tool", "tool-3", Some("tool-2"))
            .unwrap_err()
            .to_string();
        assert!(
            e.starts_with("ERROR: a device with the previous id `tool-2` is present")
                && e.contains("this board has old firmware")
                && e.contains("cargo fw build --config <printer config> --device tool")
                && !e.contains("cannot open"),
            "{e}"
        );
        // Previous id absent too: the plain message.
        let e = find_usb_for(&dir, "tool", "tool-3", Some("tool-1"))
            .unwrap_err()
            .to_string();
        assert!(
            !e.contains("ERROR") && e.contains("no Kiseki USB device"),
            "{e}"
        );
        let e = find_usb_in(&dir, "nope").unwrap_err();
        assert!(
            e.contains("no Kiseki USB device with id `nope`")
                && e.contains("found: main, manta, tool-2"),
            "{e}"
        );
        // Unreadable directory: an error, not "found: none".
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read_dir(&dir).is_err() {
            // (root can read it anyway; then this check does not apply)
            let e = find_usb_in(&dir, "x").unwrap_err();
            assert!(e.contains("cannot read"), "{e}");
        }
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(find_usb_in(&dir, "x").unwrap_err().contains("found: none"));
    }
}
