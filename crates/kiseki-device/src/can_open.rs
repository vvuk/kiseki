// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Reaching CAN devices from the CLI: by device id after a bring-up on the
//! interface (reset node ids, discovery, assignment), as a machine does.
//!
//! * `--can IF [--id ID]`, `--sensor-can IF [--sensor-id ID]`,
//!   `--a-can IF [--a-id ID]`...: without an id the bus must hold exactly
//!   one device.
//! * `--force-can-reset`: reset node ids even if another host's traffic is
//!   seen (the guard refuses otherwise).
//! * `--bitrate N`: the bus bit rate (default 1 Mbit/s; the interface's
//!   own rate is set with `ip link`), for discovery timeouts.
//! * `--can-fixed-ids` (debug/simulator only): skip discovery and use the
//!   fixed node-0 pair 0x100/0x101, e.g. against `kiseki-sim --can IF
//!   --tx-id 0x101 --rx-id 0x100`. Real firmware boots without a node id
//!   and never answers there.
//!
//! One bring-up per interface per run: several devices on one bus share it.

/// Flags shared by every CAN-using command.
#[derive(Debug, Clone, Copy, Default)]
pub struct CanFlags {
    /// `--force-can-reset`.
    pub force: bool,
    /// `--can-fixed-ids`.
    pub fixed: bool,
    /// `--bitrate N` (bus bit rate for discovery timeouts; default 1 Mbit/s).
    pub bitrate: Option<u32>,
}

#[cfg_attr(not(feature = "socketcan"), allow(dead_code))]
impl CanFlags {
    /// Read the flags from anywhere in `args`.
    pub fn from_args(args: &[String]) -> Self {
        Self {
            force: args.iter().any(|a| a == "--force-can-reset"),
            fixed: args.iter().any(|a| a == "--can-fixed-ids"),
            bitrate: args
                .iter()
                .position(|a| a == "--bitrate")
                .and_then(|i| args.get(i + 1))
                .and_then(|v| v.parse().ok()),
        }
    }
}

#[cfg(feature = "socketcan")]
mod imp {
    use super::CanFlags;
    use kiseki_host::can_discovery::{BusScan, DiscoveryOptions, bring_up};
    use kiseki_link::canlink::CanLink;
    use kiseki_link::socketcan_io::SocketCanIo;
    use std::collections::BTreeMap;

    type Link = CanLink<SocketCanIo>;
    type Err = Box<dyn std::error::Error>;

    /// Brought-up interfaces of this run.
    #[derive(Default)]
    pub struct CanBuses {
        buses: BTreeMap<String, (BusScan, Vec<(u8, Link)>)>,
    }

    impl CanBuses {
        /// The link to device `id` (or the only device) on `iface`.
        pub fn open(&mut self, iface: &str, id: Option<&str>, f: CanFlags) -> Result<Link, Err> {
            if f.fixed {
                let (tx, rx) = kiseki_link::can_discovery::node_ids(0);
                return Ok(CanLink::new(SocketCanIo::open_node(iface, rx)?, tx, rx));
            }
            if !self.buses.contains_key(iface) {
                let mut io = SocketCanIo::open_discovery(iface)?;
                let (s, links) = bring_up(
                    &mut io,
                    &kiseki_time::Clock::real(),
                    &DiscoveryOptions {
                        progress: Some(crate::devices_cmd::progress),
                        ..crate::devices_cmd::options_for(f.bitrate)
                    },
                    f.force,
                    |n| {
                        let (tx, rx) = kiseki_link::can_discovery::node_ids(n);
                        SocketCanIo::open_node(iface, rx)
                            .map(|io| CanLink::new(io, tx, rx))
                            .map_err(|e| format!("{e:?}"))
                    },
                )?;
                for w in &s.warnings {
                    eprintln!("note: {iface}: {w}");
                }
                if !s.collisions.is_empty() {
                    return Err(format!(
                        "{iface}: {} discovery key(s) held by more than one device; not used",
                        s.collisions.len()
                    )
                    .into());
                }
                self.buses.insert(iface.to_string(), (s, links));
            }
            let Some((s, links)) = self.buses.get_mut(iface) else {
                return Err("bus lost".into());
            };
            let node = match id {
                Some(id) => match s.with_id(id).as_slice() {
                    [d] => d.node,
                    [] => {
                        return Err(format!("no device `{id}` on {iface} (found: {})", s.id_list()).into());
                    }
                    _ => return Err(format!("several devices have id `{id}` on {iface}").into()),
                },
                None => match s.devices.as_slice() {
                    [d] => d.node,
                    [] => return Err(format!("no device on {iface}").into()),
                    _ => {
                        return Err(format!(
                            "{} devices on {iface} ({}): say which with the matching --...-id / --id flag",
                            s.devices.len(),
                            s.id_list()
                        )
                        .into());
                    }
                },
            }
            .ok_or("device has no node id")?;
            let p = links
                .iter()
                .position(|(n, _)| *n == node)
                .ok_or("device already opened (or did not identify)")?;
            Ok(links.swap_remove(p).1)
        }
    }
}

#[cfg(feature = "socketcan")]
pub use imp::CanBuses;
