// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `katapult` method on a CAN link (flash slice 4).
//!
//! The common sequence of slices 1 and 2 on a CAN interface: the interface
//! lock and the identity locks for the whole run; the device found by
//! Kiseki discovery (a bring-up, as any host start does) under its id, then
//! its previous id; Identify; the state reads (every one a `Never`-class
//! read) with the chip id's hash (`kiseki/describe` `uid_hash`, user
//! decision 2026-12-02: fasthash64, whose low 6 bytes are the chip's
//! Katapult CAN UUID); the refusals; the confirmation; Kiseki's own
//! bootloader request over the node link; then Katapult's admin messages:
//! the query until the node with the computed UUID answers (bounded), set
//! node id 128 for that UUID, GET_CANBUS_ID to confirm it, and slice 2's
//! session (CONNECT ... COMPLETE) over the node's byte stream; finally the
//! come-back check by a passive discovery scan (the device under its new
//! id with this build's hash).
//!
//! Bus-wide this run sends: Kiseki's discovery bring-up (resets the node
//! ids of every Kiseki device on the interface, as a host start does), the
//! query `[0x00]` (answered only by unassigned Katapult nodes) and one
//! set-id for the computed UUID (a stale node holding id 128 drops it).
//! It never sends Katapult's clear `[0x12]` (PROPOSED: a freshly reset
//! node has no id; the set-id rule frees 128 from a stale holder).

use crate::confirm;
use crate::env::{DynCan, Env, LinkSession, Session};
use crate::flow::{Known, check_known, identity_claims, owned};
use crate::katapult::can::{self, NODE_ID, NodePort, Uuid, uuid_hex};
use crate::katapult::client::{Client, KError, Port};
use crate::katflow::{confirm_reset, in_bootloader, layout_note, write_session};
use crate::{Failure, Finding, FlashPlan, Method, Request, Target};
use kiseki_host::can_discovery::{DEFAULT_BITRATE, DEVICE_LATENCY, DiscoveryOptions};
use kiseki_link::canlink::CanLink;
use kiseki_link::owner;
use kiseki_proto::SCHEMA_HASH;
use kiseki_proto::identity::katapult_can_uuid;
use kiseki_term::Message;

/// Receive filter of a discovery socket (`SocketCanIo::open_discovery`):
/// discovery ids and Kiseki's node ids.
const DISCOVERY_FILTERS: &[(u32, u32)] = &[(0x700, 0x700), (0x100, 0x780)];

/// The plan for Katapult on CAN (called by [`crate::plan`]).
pub(crate) fn plan(
    target: Target,
    request: Request,
    method: Method,
    why: String,
) -> Result<FlashPlan, Failure> {
    let who = target
        .device
        .clone()
        .unwrap_or_else(|| target.board.clone());
    if request.port.is_some() || request.dead_board || request.probe.is_some() {
        return Err(Failure::refused(
            "--port, --dead-board and --probe do not apply to Katapult on CAN: the board is reached through its \
             running Kiseki image on the CAN interface, or, already waiting in Katapult, named by --katapult-uuid",
        ));
    }
    if request.usb_path.is_some() || request.uf2_dir.is_some() {
        return Err(Failure::refused(
            "--usb-path and --uf2-dir are for the rp2040-rom method (an RP2040 in its ROM bootloader)",
        ));
    }
    let interface = match (&request.can_interface, &target.can_interface) {
        (Some(a), Some(b)) if a != b => {
            return Err(Failure::refused(format!(
                "--can-interface {a}: the config puts {who} on {b} (`interface=` of the link, or of `--config-node`); leave the flag out (or fix the config)"
            )));
        }
        (Some(i), _) | (None, Some(i)) => i.clone(),
        (None, None) => {
            return Err(Failure::refused(format!(
                "{who}: no CAN interface: a board without a printer config needs `--config-node 'link \"can\" interface=\"can0\" id=...'` (or --can-interface IF)"
            )));
        }
    };
    if let Some(u) = &request.katapult_uuid {
        crate::chip_suffix_mismatch(
            &target,
            Some(kiseki_proto::identity::chip_suffix_of_katapult_uuid(u)),
            &format!("--katapult-uuid {}", crate::flow::hex(u)),
        )?;
    }
    let finding = match (&request.katapult_uuid, &target.id) {
        (Some(u), _) => Finding::KatapultUuid {
            interface,
            uuid: *u,
        },
        (None, Some(id)) => Finding::Can {
            interface,
            id: id.clone(),
            previous: target.previous_id.clone(),
        },
        (None, None) => {
            return Err(Failure::refused(format!(
                "{who}: the image has no device id (a board-mode build or a config without `link id=`), \
                 so it cannot be found on the bus by discovery nor checked afterwards. Give the device an id \
                 (`link \"can\" id=...` in the config, or `--config-node 'link \"can\" id=...'`) and, for a board already waiting in Katapult, \
                 --katapult-uuid"
            )));
        }
    };
    if target.id.is_none() {
        return Err(Failure::refused(format!(
            "{who}: --katapult-uuid needs an image with a device id (`link \"can\" id=` in the config, or --config-node): \
             without one nothing could be checked after the flash"
        )));
    }
    let new_id = target.id.clone();
    Ok(FlashPlan {
        target,
        request,
        method,
        why,
        finding,
        new_id,
        timeouts: crate::Timeouts::default(),
    })
}

/// `--dry-run` for Katapult on CAN.
pub(crate) fn describe(p: &FlashPlan) -> String {
    let t = &p.target;
    let mut s = String::new();
    let mut line = |l: String| {
        s.push_str(&l);
        s.push('\n');
    };
    let iface = p.can_interface().unwrap_or("?").to_string();
    line(format!("flash plan for {}:", p.name()));
    line(format!("  method        katapult over CAN ({})", p.why));
    line(format!(
        "  interface     {iface} (SocketCAN, up at the bus's bit rate)"
    ));
    line(format!(
        "  image         {} (build hash {:#018x}) as raw bytes from {:#010x} (must start there and end before {:#010x})",
        t.elf.display(),
        t.build_hash,
        t.app_start,
        t.flash_end
    ));
    let locks: Vec<String> = identity_claims(p)
        .iter()
        .map(|c| match c {
            owner::Claim::Can(i) => format!("interface `{i}`"),
            owner::Claim::CanDevice { id, .. } => format!("device id `{id}`"),
            c => format!("{c:?}"),
        })
        .collect();
    line(format!(
        "  lock          {} for the whole run (refused while a daemon or another session owns them)",
        locks.join(", ")
    ));
    match &p.finding {
        Finding::KatapultUuid { uuid, .. } => {
            line(format!(
                "  find          a board ALREADY waiting in Katapult, named by --katapult-uuid {}: nothing Kiseki is sent",
                uuid_hex(uuid)
            ));
            line("  identity      NOT checked (which board answers to that UUID is not known): --katapult-uuid with --yes, else a terminal question, else refused".into());
        }
        Finding::Can { id, previous, .. } => {
            line(format!(
                "  find          Kiseki discovery on {iface} (a bring-up: resets the node ids of EVERY Kiseki device on {iface}, as a host start does), device `{id}`{}",
                previous
                    .as_ref()
                    .map(|p| format!(", else its previous id `{p}`"))
                    .unwrap_or_default()
            ));
            line(crate::firmware_change_line(&p.request));
            line("  check         Identify (schema must match this host's), then reads only (none restarts the board's host-loss timer):".into());
            line("                every motor's enable and stream state, the chip id's hash (kiseki/describe uid_hash)".into());
            line("                moving: refused".into());
            line(format!(
                "                driver enabled: {}",
                if p.request.force_release {
                    "proceed after the warning (--force-release)"
                } else {
                    "refused (--force-release proceeds after the warning)"
                }
            ));
            line("                schema differs, state or chip id not readable: refused (the Katapult UUID comes from the chip id; --katapult-uuid is the way for such a board)".into());
            line("  address       the Katapult node whose UUID is the low 6 bytes of uid_hash (fasthash64 of the chip id), wire order".into());
            line("  enter         kiseki/bootloader/enter over the node link".into());
            line(format!(
                "  wait          query [0x00] on 0x3F0 every {} ms for up to {} s until that UUID answers on 0x3F1; other nodes ignored",
                p.timeouts.poll.as_millis(),
                p.timeouts.bootloader.as_secs()
            ));
        }
        Finding::ById { .. } | Finding::Port(_) | Finding::ProbeOnly { .. } => {}
    }
    line(format!(
        "  bus-wide      sent on 0x3F0: query [0x00] (only Katapult nodes without a node id answer) and set node id \
         [0x11, uuid, {NODE_ID}] (a stale node holding {NODE_ID} drops it); NEVER clear [0x12]"
    ));
    let (tx, rx) = can::node_ids(NODE_ID);
    line(format!(
        "  session       node id {NODE_ID} ({tx:#x} host->node, {rx:#x} node->host): GET_CANBUS_ID must give that UUID; CONNECT: application start {:#010x}, MCU {}, block a multiple of 4 up to {}",
        t.app_start,
        t.chip,
        crate::katflow::MAX_BLOCK
    ));
    line("  write         SEND_BLOCK per block (Katapult erases each page just before writing it), EOF".into());
    line(
        "  verify        REQUEST_BLOCK of every block, compared with the image; then COMPLETE"
            .into(),
    );
    line(format!(
        "  come back     a passive discovery scan of {iface} finds `{}` within {} s, build hash {:#018x}",
        p.new_id.clone().unwrap_or_default(),
        p.timeouts.come_back.as_secs(),
        t.build_hash
    ));
    line("  interrupt     Ctrl-C/SIGTERM/SIGHUP stop between blocks; the board is left waiting in Katapult (rerun with --katapult-uuid)".into());
    line("  nothing is touched by --dry-run".into());
    s
}

/// Recovery for a board left waiting in Katapult on CAN: a line of its own
/// at the end of a failure.
fn recover(iface: &str, uuid: &Uuid) -> String {
    format!(
        "recover: run again with --katapult-uuid {} --yes on {iface} while it waits, or flash it by hand with a debug probe (fw/README.md)",
        uuid_hex(uuid)
    )
}

fn options(p: &FlashPlan) -> DiscoveryOptions {
    DiscoveryOptions::for_bitrate(
        p.target.can_bitrate.unwrap_or(DEFAULT_BITRATE),
        DEVICE_LATENCY,
    )
}

/// Unassigned Katapult nodes on the interface, as the heading and items of
/// the list at the end of a failure (a query: only such nodes answer it).
fn waiting(env: &mut dyn Env, iface: &str) -> (String, Vec<String>) {
    let clock = env.clock();
    let r = env
        .can_port(iface, &[(can::ADMIN_REPLY_ID, 0x7ff)])
        .and_then(|mut b| can::query(&mut b, &clock, crate::katapult::assumed::CAN_QUERY_WAIT));
    match r {
        Ok(q) => (
            format!("Katapult nodes on {iface}"),
            q.nodes.iter().map(uuid_hex).collect(),
        ),
        Err(e) => (format!("Katapult query on {iface} failed"), vec![e]),
    }
}

/// The run (called by [`crate::flash`] once the image is loaded); `check`:
/// [`crate::precheck`], which stops before the confirmation.
pub(crate) fn flash(
    p: &FlashPlan,
    env: &mut dyn Env,
    img: &[u8],
    check: bool,
) -> Result<String, Failure> {
    let name = p.name();
    let iface = p
        .can_interface()
        .ok_or_else(|| Failure::refused(format!("{name}: no CAN interface")))?
        .to_string();
    // 4.2: the interface and the identity locks, for the whole run.
    let _locks = owner::claim_all(&identity_claims(p)).map_err(|e| owned(&name, &e))?;
    match &p.finding {
        Finding::KatapultUuid { .. } if check => Err(Failure::refused(format!(
            "{name} is named by --katapult-uuid: a board already in its bootloader is flashed alone (--device)"
        ))),
        Finding::KatapultUuid { uuid, .. } => already_in(p, env, &name, &iface, *uuid, img),
        Finding::Can { id, previous, .. } => running(p, env, &iface, id, previous, img, check),
        _ => Err(Failure::refused(format!("{name}: not a CAN plan"))),
    }
}

fn running(
    p: &FlashPlan,
    env: &mut dyn Env,
    iface: &str,
    id: &str,
    previous: &Option<String>,
    img: &[u8],
    check: bool,
) -> Result<String, Failure> {
    let name = &p.name();
    let clock = env.clock();
    let opts = options(p);
    // 4.1: Kiseki discovery (a bring-up, as a host start does).
    env.heading(name, &format!("{iface}:{id}"));
    let mut disc = DynCan(
        env.can_port(iface, DISCOVERY_FILTERS)
            .map_err(|e| Failure::refused(format!("{name}: {e}")))?,
    );
    let up = {
        let env2: &mut dyn Env = env;
        kiseki_host::can_discovery::bring_up(&mut disc, &clock, &opts, false, |n| {
            let (tx, rx) = kiseki_link::can_discovery::node_ids(n);
            env2.can_port(iface, &[(rx, 0x7ff)])
                .map(|b| CanLink::with_clock(DynCan(b), tx, rx, clock.clone()))
        })
    };
    drop(disc);
    let (scan, mut links) = up.map_err(|e| {
        Failure::refused(format!("{name}: Kiseki discovery on {iface} failed ({e})"))
    })?;
    for w in &scan.warnings {
        env.notice(&format!("{iface}: {w}"));
    }
    let found = match scan.with_id(id).as_slice() {
        [d] => Some(((*d).clone(), id.to_string())),
        [] => None,
        many => {
            return Err(Failure::refused(format!(
                "{} devices answer with id `{id}` on {iface}: which one is {name} cannot be told",
                many.len()
            )));
        }
    };
    let found = match (found, previous) {
        (Some(f), _) => f,
        (None, Some(pr)) => match scan.with_id(pr).as_slice() {
            [d] => {
                env.notice(&format!(
                    "Found under its previous id `{pr}`, comes back as `{id}`"
                ));
                ((*d).clone(), pr.clone())
            }
            _ => return Err(not_found(env, name, iface, id, previous, &scan.id_list())),
        },
        (None, None) => return Err(not_found(env, name, iface, id, previous, &scan.id_list())),
    };
    let (dev, answered_id) = found;
    let ident = dev.identity.clone().map_err(|e| {
        Failure::refused(format!("{name} on {iface} did not give its identity ({e})"))
    })?;
    let l = format!(
        "Found Kiseki image `{answered_id}`, build hash {}",
        kiseki_term::bold(format!("{:#018x}", ident.build_hash))
    );
    env.line(&l);
    if ident.schema_hash != SCHEMA_HASH {
        let (heading, nodes) = waiting(env, iface);
        return Err(Failure::refused(
            Message::error(format!(
                "{name} runs an image on another schema ({:#018x}, this host {SCHEMA_HASH:#018x})",
                ident.schema_hash
            ))
            .detail("its chip id cannot be read, so the Katapult node it would become cannot be addressed")
            .help("put it into Katapult another way (its double reset or button) and run with --katapult-uuid <its UUID>")
            .list(heading, nodes),
        ));
    }
    // The image against the one the board runs (K-622).
    match crate::firmware_change(
        p.target.build_hash,
        "the image is for",
        &p.target.board,
        ident.build_hash,
        "the board runs",
        &p.request,
    ) {
        Ok(Some(n)) => env.notice(&n),
        Ok(None) => {}
        Err(why) => {
            return Err(Failure::refused((*why).prefixed(name)));
        }
    }
    let node = dev.node.ok_or_else(|| {
        Failure::refused(format!(
            "{name} has no node id after the bring-up of {iface}"
        ))
    })?;
    let pos = links
        .iter()
        .position(|(n, _)| *n == node)
        .ok_or_else(|| Failure::refused(format!("{name}: no link to node {node}")))?;
    let link = links.swap_remove(pos).1;
    drop(links);
    let mut session = LinkSession {
        client: kiseki_host::Client::new(link),
    };
    let st = session.read_state().map_err(|e| {
        Failure::refused(
            Message::error(format!(
                "{name}: its state and chip id could not be read ({e})"
            ))
            .detail("on CAN the Katapult node is addressed by the chip id, so an unknown state is not accepted here"),
        )
    })?;
    let Some(h) = st.uid_hash else {
        let (heading, nodes) = waiting(env, iface);
        return Err(Failure::refused(
            Message::error(format!(
                "{name} reports no chip id (uid_hash 0): the UUID of its Katapult node is not known"
            ))
            .help("put it into Katapult another way and run with --katapult-uuid <its UUID>")
            .list(heading, nodes),
        ));
    };
    let uuid = katapult_can_uuid(h);
    let (reasons, _) = check_known(p, env, name, &Known::State(st))?;

    // A node with this UUID must not be waiting already: the board runs
    // Kiseki, so one would be another chip with the same UUID.
    let qport = env
        .can_port(iface, &[(can::ADMIN_REPLY_ID, 0x7ff)])
        .map_err(|e| Failure::refused(format!("{name}: {e}")))?;
    let mut qport = qport;
    let before =
        can::query(&mut qport, &clock, crate::katapult::assumed::CAN_QUERY_WAIT).map_err(|e| {
            Failure::refused(format!(
                "{name}: the Katapult query on {iface} failed ({e})"
            ))
        })?;
    if before.nodes.contains(&uuid) {
        return Err(Failure::refused(format!(
            "a Katapult node with {name}'s UUID {} already waits on {iface} while {name} runs Kiseki: two chips with one UUID?",
            uuid_hex(&uuid)
        )));
    }
    if !before.nodes.is_empty() {
        env.notice(&format!(
            "Ignoring {} other Katapult node(s) on {iface}: {}",
            before.nodes.len(),
            before
                .nodes
                .iter()
                .map(uuid_hex)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if check {
        crate::katflow::unconfirmable(env, name, &reasons)?;
        return Ok(crate::flow::prechecked(name));
    }
    // Before the notice that says the reset is about to happen (K-776).
    crate::flow::stop_if_interrupted(env, name)?;
    env.gap();
    env.notice(&format!(
        "Resetting into Katapult (UUID {}) to write {} bytes",
        uuid_hex(&uuid),
        img.len()
    ));
    confirm_reset(p, env, name, &reasons)?;

    env.hold_interrupts(true);
    let r = (|| {
        match session.enter_bootloader() {
            Ok(
                kiseki_proto::BootloaderKind::Katapult | kiseki_proto::BootloaderKind::Simulated,
            ) => {
                env.gap();
                env.line("Entering Katapult...");
            }
            Ok(k) => {
                return Err(Failure::refused_written(
                    Message::error(format!(
                        "{name} runs an image built for bootloader {k:?}, not Katapult: it would not reset into Katapult"
                    ))
                    .help("flash it by the method its image was built for"),
                ));
            }
            Err(e) if e.starts_with("refused") => {
                return Err(Failure::refused_written(format!(
                    "{name} refused to enter its bootloader ({e})"
                )));
            }
            Err(e) => {
                env.gap();
                env.notice(&format!(
                    "No reply to the bootloader request ({e}); it may be resetting"
                ));
            }
        }
        drop(session);
        wait_for_node(p, env, name, iface, &uuid, &mut qport)?;
        drop(qport);
        session_write(p, env, name, iface, &uuid, img)?;
        come_back(p, env, name, iface, Some(&answered_id))
    })();
    env.hold_interrupts(false);
    r
}

fn not_found(
    env: &mut dyn Env,
    name: &str,
    iface: &str,
    id: &str,
    previous: &Option<String>,
    seen: &str,
) -> Failure {
    let (heading, nodes) = waiting(env, iface);
    Failure::refused(
        Message::error(format!(
            "{name}: no Kiseki device `{id}`{} on {iface} (found: {seen})",
            previous
                .as_ref()
                .map(|pr| format!(" or `{pr}`"))
                .unwrap_or_default(),
        ))
        .help("a board already waiting in Katapult is written only when named: --katapult-uuid <its UUID>")
        .list(heading, nodes),
    )
}

/// Query until the node with `uuid` answers (it has no node id after the
/// reset, open question 9), at most `timeouts.bootloader`.
fn wait_for_node(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    iface: &str,
    uuid: &Uuid,
    q: &mut Box<dyn can::CanPort>,
) -> Result<(), Failure> {
    let clock = env.clock();
    let end = clock.now() + p.timeouts.bootloader;
    let mut seen: Vec<Uuid> = Vec::new();
    loop {
        let r = can::query(q, &clock, crate::katapult::assumed::CAN_QUERY_WAIT).map_err(|e| {
            Failure::failed(
                Message::error(format!(
                    "the Katapult query on {iface} failed ({e}) after {name} was asked to reset: nothing was written"
                ))
                .detail(recover(iface, uuid)),
            )
        })?;
        if r.nodes.contains(uuid) {
            env.line(&format!("Found Katapult node {}", uuid_hex(uuid)));
            return Ok(());
        }
        for u in r.nodes {
            if !seen.contains(&u) {
                seen.push(u);
            }
        }
        if env.interrupted() {
            return Err(in_bootloader(
                Message::error(format!(
                    "interrupted while waiting for {name}'s bootloader: nothing was written"
                ))
                .detail("its old image is intact; it waits in Katapult (power-cycle to start the old image) or runs the old image")
                .detail(recover(iface, uuid)),
            ));
        }
        if clock.now() >= end {
            return Err(Failure::failed(
                Message::error(format!(
                    "Katapult UUID {}: no answer on {iface} within {} s, nothing was written",
                    uuid_hex(uuid),
                    p.timeouts.bootloader.as_secs()
                ))
                .detail(format!(
                    "{name} is probably running its old image (the reset did not reach Katapult; power-cycle to start it), or its Katapult \
                     has another UUID than the chip id gives (hardware test 238)"
                ))
                .detail(recover(iface, uuid))
                .help(format!(
                    "check `ks-device devices --can {iface}`; a Katapult built for another bit rate is not heard"
                ))
                .list(
                    format!("Katapult nodes on {iface}"),
                    seen.iter().map(uuid_hex).collect(),
                ),
            ));
        }
        clock.sleep(p.timeouts.poll);
    }
}

/// Set node id 128 for `uuid`, confirm with GET_CANBUS_ID, then slice 2's
/// session.
fn session_write(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    iface: &str,
    uuid: &Uuid,
    img: &[u8],
) -> Result<(), Failure> {
    let again = recover(iface, uuid);
    let (_, rx) = can::node_ids(NODE_ID);
    let mut bus = env.can_port(iface, &[(rx, 0x7ff)]).map_err(|e| {
        in_bootloader(
            Message::error(format!(
                "{name} waits in Katapult on {iface} but the interface cannot be opened ({e})"
            ))
            .detail("its old image is intact (power-cycle to start it)")
            .detail(again.clone()),
        )
    })?;
    can::set_node(&mut bus, uuid, NODE_ID).map_err(|e| {
        in_bootloader(
            Message::error(format!(
                "set node id on {iface} failed ({e}): nothing was written, {name}'s old image is intact"
            ))
            .detail(again.clone()),
        )
    })?;
    let clock = env.clock();
    let port: Box<dyn Port> = Box::new(NodePort::new(bus, clock.clone(), NODE_ID));
    let mut c = Client::new(port, clock);
    let at = format!("{iface} (UUID {}, node {NODE_ID})", uuid_hex(uuid));
    match c.get_canbus_id() {
        Ok(u) if u == *uuid => {}
        Ok(u) => {
            // Not ours: nothing more is sent to it.
            return Err(in_bootloader(
                Message::error(format!(
                    "the node given id {NODE_ID} on {iface} reports UUID {}, not {}: nothing was written to it",
                    uuid_hex(&u),
                    uuid_hex(uuid)
                ))
                .detail(format!(
                    "{name} waits in Katapult with its old image intact"
                ))
                .detail(again),
            ));
        }
        Err(e) => {
            let note = layout_note(match &e {
                KError::Layout { assumption, .. } => Some(*assumption),
                _ => None,
            });
            return Err(in_bootloader(
                Message::error(format!(
                    "Katapult UUID {} on {iface} does not answer GET_CANBUS_ID as expected ({e})",
                    uuid_hex(uuid)
                ))
                .detail(format!(
                    "nothing was written, {name}'s old image is intact (power-cycle to start it)"
                ))
                .detail_opt(note)
                .detail(again),
            ));
        }
    }
    write_session(p, env, name, c, img, &at, &again)
}

/// A board already waiting in Katapult, named by `--katapult-uuid`.
fn already_in(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    iface: &str,
    uuid: Uuid,
    img: &[u8],
) -> Result<String, Failure> {
    let hex = uuid_hex(&uuid);
    env.heading(name, &format!("{iface}:{hex}"));
    env.gap();
    env.notice("Writing image directly");
    confirm::ask(
        env,
        p.request.yes,
        true,
        &format!("--katapult-uuid {hex}"),
        name,
        "which board answers to that UUID is not known, only its chip family and application start, after CONNECT",
    )?;
    env.hold_interrupts(true);
    let r = (|| {
        // Informational: an unassigned node answers the query; one that
        // still holds an id (an interrupted run) does not, and the set-id
        // below reaches it either way.
        let clock = env.clock();
        if let Ok(mut q) = env.can_port(iface, &[(can::ADMIN_REPLY_ID, 0x7ff)])
            && let Ok(r) = can::query(&mut q, &clock, crate::katapult::assumed::CAN_QUERY_WAIT)
        {
            env.gap();
            if r.nodes.contains(&uuid) {
                env.line(&format!("Katapult UUID {hex} answers on {iface}"));
            } else {
                env.notice(&format!("Katapult UUID {hex}: setting node id"));
            }
        }
        session_write(p, env, name, iface, &uuid, img).map_err(|mut f| {
            if f.message.to_string().contains("does not answer GET_CANBUS_ID") {
                let (heading, nodes) = waiting(env, iface);
                f = Failure::refused_written(
                    Message::error(format!(
                        "Katapult UUID {hex}: no answer on {iface}, nothing was written"
                    ))
                    .help("check the UUID, that the board waits in Katapult, and that Katapult runs at the bus's bit rate")
                    .list(heading, nodes),
                );
            }
            f
        })?;
        come_back(p, env, name, iface, None)
    })();
    env.hold_interrupts(false);
    r
}

/// 4.4 on CAN: a passive discovery scan until the device answers under its
/// new id; its identity must carry this host's schema and this run's build
/// hash.
fn come_back(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    iface: &str,
    old_id: Option<&str>,
) -> Result<String, Failure> {
    let new_id = p.new_id.clone().unwrap_or_default();
    let clock = env.clock();
    let opts = options(p);
    let end = clock.now() + p.timeouts.come_back;
    let mut seen;
    loop {
        let scan = env.can_port(iface, DISCOVERY_FILTERS).and_then(|b| {
            kiseki_host::can_discovery::passive_scan(&mut DynCan(b), &clock, &opts)
                .map_err(|e| e.to_string())
        });
        match scan {
            Ok(s) => {
                seen = s.id_list();
                if let [d] = s.with_id(&new_id).as_slice()
                    && let Ok(ident) = &d.identity
                {
                    if let Some(m) = crate::flow::schema_only_differs(
                        name,
                        &new_id,
                        ident.build_hash,
                        ident.schema_hash,
                        p.target.build_hash,
                    ) {
                        return Err(Failure::failed(m));
                    }
                    if ident.schema_hash != SCHEMA_HASH || ident.build_hash != p.target.build_hash {
                        return Err(Failure::failed(
                            Message::error(format!(
                                "{name} came back as `{new_id}` with build hash {:#018x}{}, not {:#018x}",
                                ident.build_hash,
                                if ident.schema_hash == SCHEMA_HASH {
                                    String::new()
                                } else {
                                    format!(
                                        " (schema {:#018x}, this host {SCHEMA_HASH:#018x})",
                                        ident.schema_hash
                                    )
                                },
                                p.target.build_hash,
                            ))
                            .detail(kiseki_board::build_word::explain(
                                p.target.build_hash,
                                "the image is for",
                                Some(&p.target.board),
                                ident.build_hash,
                                "the board runs",
                                &[],
                            ))
                            .help("the bootloader started an image other than the one written: run this again"),
                        ));
                    }
                    return Ok(format!("Device is ready as '{new_id}'"));
                }
            }
            Err(e) => seen = format!("scan failed: {e}"),
        }
        if clock.now() >= end {
            break;
        }
        if env.interrupted() {
            return Err(Failure::failed(
                Message::error(format!(
                    "interrupted while waiting for {name}: the image was written and the board started, but was not checked"
                ))
                .help(format!("check it with `ks-device devices --can {iface}`")),
            ));
        }
        clock.sleep(p.timeouts.poll);
    }
    let old = old_id
        .filter(|o| *o != new_id && seen.split(", ").any(|s| s == *o))
        .map(|o| format!("still on {iface} under its old id `{o}`: the new image did not start"));
    Err(Failure::failed(
        Message::error(format!(
            "{name} did not come back as `{new_id}` on {iface} within {} s (devices seen: {seen})",
            p.timeouts.come_back.as_secs()
        ))
        .detail_opt(old)
        .detail("the image was written and read back through Katapult, then started; the board may wait in Katapult again")
        .help(format!(
            "check `ks-device devices --can {iface}`; to flash again, reach Katapult by its double reset or button \
             and run with --katapult-uuid <its UUID>"
        )),
    ))
}
