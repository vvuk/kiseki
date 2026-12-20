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
//! An image on another schema (K-924, user decisions 2026-12-16): its
//! state is unknown (the confirmation of an unknown state); the chip id
//! comes from the frozen `kiseki/chip-id`; an image older than that
//! message is reset all the same (the bootloader request is frozen too)
//! and its node is the one Katapult node that is new after the request
//! (several queries before it, a few more after the first new answer),
//! checked against the chip suffix of its running id when it has one;
//! none or several new nodes: nothing is written, `--katapult-uuid` is the
//! way on. For a board that cannot be reset into Katapult by hand (the
//! EBB36 toolhead), this is the way an older image is flashed.
//!
//! Bus-wide this run sends: Kiseki's discovery bring-up (resets the node
//! ids of every Kiseki device on the interface, as a host start does), the
//! query `[0x00]` (answered only by unassigned Katapult nodes) and one
//! set-id for the computed UUID (a stale node holding id 128 drops it).
//! It never sends Katapult's clear `[0x12]` (PROPOSED: a freshly reset
//! node has no id; the set-id rule frees 128 from a stale holder).
//!
//! A board running Klipper (K-925, user decisions 2026-12-16): only when
//! named by `--katapult-uuid`, and only when that UUID answers the query
//! as another firmware's node (assumed, not verified: then no Klipper host
//! holds it); its state is unknown and its identity unchecked, both
//! confirmed, and the confirmation names that no Klipper host may run for
//! the board; queried once more right before, then that firmware's reboot
//! request `[0x02, uuid]` and the flow of a board waiting in Katapult. A
//! node that does not answer (perhaps a Klipper host gave it an id) is
//! never asked to reboot. Traffic on node 128's ids during the first query
//! refuses every `--katapult-uuid` run before the set-id.

use crate::backup::{LinkRec, Origin, Ran};
use crate::confirm;
use crate::env::{DynCan, EnterError, Env, LinkSession, Session};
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
use kiseki_time::Clock;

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
        image_id: None,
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
            line(format!(
                "  klipper       if that UUID answers the query as another firmware (Klipper): state unknown too, and no Klipper host \
                 may run for it (a terminal question, else --yes --accept-unknown-state); queried again, then [0x02, {}] on \
                 0x3F0 asks it to reboot into Katapult; a node that does not answer is never asked; traffic on node \
                 {NODE_ID}'s ids during the first query refuses the run",
                uuid_hex(uuid)
            ));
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
            line("  check         Identify, then reads only (none restarts the board's host-loss timer):".into());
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
            line(
                "                state or chip id not readable on this host's schema: refused"
                    .into(),
            );
            line(format!(
                "                another schema: state unknown, {}; the chip id from kiseki/chip-id (frozen across schemas)",
                if p.request.accept_unknown_state {
                    "proceed after the warning (--accept-unknown-state)"
                } else {
                    "asks on a terminal, else refused (--accept-unknown-state)"
                }
            ));
            line("  address       the Katapult node whose UUID is the low 6 bytes of uid_hash (fasthash64 of the chip id), wire order".into());
            line(format!(
                "                an image on another schema without kiseki/chip-id: the one Katapult node new on {iface} after the request \
                 ({BEFORE_QUERIES} queries after the confirmation, {SETTLE_QUERIES} more after the first new answer), its UUID checked against \
                 the image's chip suffix when it has one; without one a terminal is asked whether that UUID is the board (no flag answers it), \
                 no terminal: refused before the reset; none or several new: nothing written, --katapult-uuid"
            ));
            line("  enter         kiseki/bootloader/enter over the node link (frozen across schemas)".into());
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
         [0x11, uuid, {NODE_ID}] (a stale node holding {NODE_ID} drops it); NEVER clear [0x12]; \
         [0x02, uuid] only for a Klipper node named by --katapult-uuid (above)"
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
        Ok(q) if q.others.is_empty() => (
            format!("Katapult nodes on {iface}"),
            q.nodes.iter().map(uuid_hex).collect(),
        ),
        // Another firmware's nodes that no host holds (K-925): named too,
        // as --katapult-uuid moves such a board.
        Ok(q) => (
            format!("Nodes answering the Katapult query on {iface}"),
            q.nodes
                .iter()
                .map(|u| format!("{} (Katapult)", uuid_hex(u)))
                .chain(
                    q.others
                        .iter()
                        .map(|u| format!("{} (another firmware, e.g. Klipper)", uuid_hex(u))),
                )
                .collect(),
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
    // A restore: the record's UUID, before anything is sent.
    if let Finding::KatapultUuid { uuid, .. } = &p.finding {
        crate::restore::check_uuid(p, uuid)?;
    }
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
    let other_schema = ident.schema_hash != SCHEMA_HASH;
    // The image against the one the board runs (K-622); a backup writes
    // no image.
    match crate::firmware_change(
        p.target.build_hash,
        "the image is for",
        &p.target.board,
        ident.build_hash,
        "the board runs",
        &p.request,
    ) {
        _ if p.request.no_image() => {}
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
    let (known, node_is) = if other_schema {
        another_schema(
            p,
            env,
            name,
            iface,
            &answered_id,
            ident.schema_hash,
            &mut session,
        )?
    } else {
        let st = session.read_state().map_err(|e| {
            Failure::refused(
                Message::error(format!(
                    "{name}: its state and chip id could not be read ({e})"
                ))
                .detail("on CAN the Katapult node is addressed by the chip id, so an unknown state is not accepted here"),
            )
        })?;
        let Some(h) = st.uid_hash else {
            return Err(no_chip_id(env, name, iface, "uid_hash 0"));
        };
        (Known::State(st), NodeIs::Uuid(katapult_can_uuid(h)))
    };
    let (reasons, _) = check_known(p, env, name, &known)?;
    // A restore: the record's UUID, before anything is sent.
    if let NodeIs::Uuid(uuid) = &node_is {
        crate::restore::check_uuid(p, uuid)?;
    }

    let qport = env
        .can_port(iface, &[(can::ADMIN_REPLY_ID, 0x7ff)])
        .map_err(|e| Failure::refused(format!("{name}: {e}")))?;
    let mut qport = qport;
    // Nodes waiting before the question (one query). When the board's node
    // is to be told by being new, the nodes before the request are queried
    // again after the question (`before_request`).
    let mut before: Vec<Uuid> = Vec::new();
    query_into(&mut before, &mut qport, &clock, name, iface)?;
    if let NodeIs::Uuid(uuid) = &node_is
        && before.contains(uuid)
    {
        // The board runs Kiseki, so one would be another chip with the
        // same UUID.
        return Err(Failure::refused(format!(
            "a Katapult node with {name}'s UUID {} already waits on {iface} while {name} runs Kiseki: two chips with one UUID?",
            uuid_hex(uuid)
        )));
    }
    if !before.is_empty() {
        env.notice(&format!(
            "Ignoring {} other Katapult node(s) on {iface}: {}",
            before.len(),
            before.iter().map(uuid_hex).collect::<Vec<_>>().join(", ")
        ));
    }
    if check {
        crate::katflow::unconfirmable(env, name, &reasons)?;
        return Ok(crate::flow::prechecked(name));
    }
    // Before the notice that says the reset is about to happen (K-776).
    crate::flow::stop_if_interrupted(env, name)?;
    env.gap();
    match &node_is {
        NodeIs::Uuid(uuid) => env.notice(&format!(
            "Resetting into Katapult (UUID {}) {}",
            uuid_hex(uuid),
            crate::backup::purpose(p, img)
        )),
        NodeIs::New { .. } => env.notice(&format!(
            "Resetting into Katapult {}; its node is the one new Katapult node on {iface}",
            crate::backup::purpose(p, img)
        )),
    }
    let ran = Ran::Kiseki {
        device_id: answered_id.clone(),
        build_hash: ident.build_hash,
        image_id: ident.image_id,
    };
    let uid_hash = match &known {
        Known::State(st) => st.uid_hash,
        Known::Unknown(_) => None,
    };
    confirm_reset(p, env, name, &reasons)?;
    if let NodeIs::New { .. } = &node_is {
        before_request(p, env, name, iface, &mut before, &mut qport)?;
    }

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
            Err(e @ EnterError::Refused(_)) => {
                return Err(Failure::refused_written(format!(
                    "{name} refused to enter its bootloader ({e})"
                )));
            }
            Err(EnterError::NotUnderstood(e)) => {
                let (heading, nodes) = waiting(env, iface);
                return Err(Failure::refused_written(
                    Message::error(format!(
                        "{name} does not know the bootloader request ({e}): its image is older than the request (2026-12-03)"
                    ))
                    .help(by_uuid_help(iface))
                    .list(heading, nodes),
                ));
            }
            Err(EnterError::NoReply(e)) => {
                env.gap();
                env.notice(&format!(
                    "No reply to the bootloader request ({e}); it may be resetting"
                ));
            }
        }
        drop(session);
        let uuid = match &node_is {
            NodeIs::Uuid(uuid) => {
                wait_for_node(p, env, name, iface, uuid, &mut qport, false)?;
                *uuid
            }
            NodeIs::New { suffix_of } => {
                wait_for_new_node(p, env, name, iface, &before, suffix_of.as_ref(), &mut qport)?
            }
        };
        drop(qport);
        session_write(p, env, name, iface, &uuid, img, &ran, uid_hash)?;
        if p.request.no_image() {
            return come_back_backup(p, env, name, iface, &uuid, &ran);
        }
        come_back(p, env, name, iface, Some(&answered_id))
    })();
    env.hold_interrupts(false);
    r
}

/// Queries before the request when the board's node is told by being new
/// (an image without the chip-id message), taken after the confirmation
/// (review finding 2: a node that enters Katapult while the question
/// waits is not new).
const BEFORE_QUERIES: usize = 3;

/// One Katapult query, its nodes added to `into`.
fn query_into(
    into: &mut Vec<Uuid>,
    q: &mut Box<dyn can::CanPort>,
    clock: &kiseki_time::Clock,
    name: &str,
    iface: &str,
) -> Result<(), Failure> {
    let r = can::query(q, clock, crate::katapult::assumed::CAN_QUERY_WAIT).map_err(|e| {
        Failure::refused(format!(
            "{name}: the Katapult query on {iface} failed ({e})"
        ))
    })?;
    for u in r.nodes {
        if !into.contains(&u) {
            into.push(u);
        }
    }
    Ok(())
}

/// The nodes waiting right before the request, when the board's node is
/// told by being new: [`BEFORE_QUERIES`] queries (one missed reply would
/// make a waiting node look new) after the confirmation, added to `before`.
fn before_request(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    iface: &str,
    before: &mut Vec<Uuid>,
    q: &mut Box<dyn can::CanPort>,
) -> Result<(), Failure> {
    let clock = env.clock();
    let had = before.len();
    for i in 0..BEFORE_QUERIES {
        if i > 0 {
            clock.sleep(p.timeouts.poll);
        }
        query_into(before, q, &clock, name, iface)?;
    }
    if before.len() > had {
        env.notice(&format!(
            "Also ignoring Katapult node(s) that appeared on {iface} meanwhile: {}",
            before[had..]
                .iter()
                .map(uuid_hex)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    Ok(())
}
/// Queries after the first new node answered, so a second new node is seen
/// too before one is taken as the board.
const SETTLE_QUERIES: usize = 2;

/// How the board's Katapult node is known.
enum NodeIs {
    /// By the UUID its chip id gives (`kiseki/describe` on this host's
    /// schema, the frozen `kiseki/chip-id` on another).
    Uuid(Uuid),
    /// An image on another schema without the chip-id message (K-924
    /// decision 2b): the one node that is new after the request, checked
    /// against the target's chip suffix when it has one (`(id, suffix)`);
    /// without one the user is asked on a terminal whether its UUID is the
    /// board (user decision 2026-12-16).
    New {
        suffix_of: Option<(String, [u8; 4])>,
    },
}

/// Help naming --katapult-uuid and where its UUID comes from.
fn by_uuid_help(iface: &str) -> String {
    format!(
        "once it waits in Katapult, run with --katapult-uuid <its UUID>: the Katapult nodes waiting on {iface} are listed below \
         (the Katapult query; every refusal of this command lists them)"
    )
}

/// The board reports no chip id: its node cannot be addressed.
fn no_chip_id(env: &mut dyn Env, name: &str, iface: &str, what: &str) -> Failure {
    let (heading, nodes) = waiting(env, iface);
    Failure::refused(
        Message::error(format!(
            "{name} reports no chip id ({what}): the UUID of its Katapult node is not known"
        ))
        .help(by_uuid_help(iface))
        .list(heading, nodes),
    )
}

/// A board on another schema (K-924): its state is unknown (confirmed as
/// any unknown state); its node is known by the frozen chip-id message, or,
/// on an image older than it, as the one new node after the request.
fn another_schema<L: kiseki_link::BlockingLink>(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    iface: &str,
    answered_id: &str,
    schema: u64,
    session: &mut LinkSession<L>,
) -> Result<(Known, NodeIs), Failure>
where
    L::Error: std::fmt::Debug,
{
    let known = Known::Unknown(format!(
        "its image has another schema ({schema:#018x}, this host {SCHEMA_HASH:#018x}): its state cannot be read"
    ));
    let node_is = match session.chip_id() {
        Ok(Some(0)) => return Err(no_chip_id(env, name, iface, "kiseki/chip-id 0")),
        Ok(Some(h)) => {
            crate::chip_suffix_mismatch(
                &p.target,
                kiseki_proto::identity::chip_suffix(h),
                "its chip id's hash, kiseki/chip-id",
            )?;
            NodeIs::Uuid(katapult_can_uuid(h))
        }
        r => {
            if let Err(e) = r {
                env.notice(&format!("No chip id from {name} ({e})"));
            }
            // A chip suffix to check the new node against: only the
            // target's, when it is chip-suffixed (review finding 3: a chosen
            // id like `tool-cafe` only looks suffixed). A running id of the
            // same prefix carries the board's real suffix: checked now,
            // before the reset.
            let suffix_of = target_suffix(&p.target);
            if let Some((_, prefix, _)) = &suffix_of
                && let Some((rp, rs)) = kiseki_proto::identity::split_chip_suffixed_id(answered_id)
                && rp == prefix
                && let Ok(rs) = <[u8; 4]>::try_from(rs.as_bytes())
            {
                crate::chip_suffix_mismatch(
                    &p.target,
                    Some(rs),
                    &format!("the suffix of its running id `{answered_id}`"),
                )?;
            }
            let suffix_of = suffix_of.map(|(id, _, s)| (id, s));
            if suffix_of.is_none() && !env.interactive() {
                return Err(unchecked_new_node(env, name, iface, answered_id));
            }
            env.notice(&format!(
                "{name}'s image has no chip-id message: its Katapult node will be the one new node on {iface} after the reset{}",
                suffix_of
                    .as_ref()
                    .map(|(_, s)| format!(", its UUID starting with {}", String::from_utf8_lossy(s)))
                    .unwrap_or_default()
            ));
            NodeIs::New { suffix_of }
        }
    };
    Ok((known, node_is))
}

/// The target's chip suffix: `(full id, prefix, suffix)` when its image is
/// chip-suffixed.
fn target_suffix(t: &Target) -> Option<(String, String, [u8; 4])> {
    let id = t.id.as_deref().filter(|_| t.chip_suffix)?;
    let (prefix, s) = kiseki_proto::identity::split_chip_suffixed_id(id)?;
    let s = <[u8; 4]>::try_from(s.as_bytes()).ok()?;
    Some((id.to_string(), prefix.to_string(), s))
}

/// Refused before the reset (user decision 2026-12-16): the one new node
/// could not be checked against a chip suffix, and there is no terminal to
/// ask whether it is the board.
fn unchecked_new_node(env: &mut dyn Env, name: &str, iface: &str, answered_id: &str) -> Failure {
    let (heading, nodes) = waiting(env, iface);
    Failure::refused(
        Message::error(format!(
            "{name}: its image has no chip-id message and its id `{answered_id}` no chip suffix, so its Katapult node \
             after the reset could not be checked, and there is no terminal to ask: nothing was reset"
        ))
        .detail("--yes and --accept-unknown-state do not answer this question")
        .help("run it on a terminal: the UUID of the one new Katapult node is shown and you are asked whether it is this board")
        .help(format!(
            "or reset it with `ks-device --can {iface} --id {answered_id} bootloader`, list the waiting nodes with the Katapult query \
             (`python3 flashtool.py -i {iface} -q`; the board is the one not listed below), then run with --katapult-uuid <its UUID> --yes"
        ))
        .list(heading, nodes),
    )
}

/// The one Katapult node new since `before` (K-924 decision 2b): query
/// until a new node answers (at most `timeouts.bootloader`), then twice
/// more; exactly one new node, with the expected chip suffix when one is
/// known, is the board.
fn wait_for_new_node(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    iface: &str,
    before: &[Uuid],
    suffix_of: Option<&(String, [u8; 4])>,
    q: &mut Box<dyn can::CanPort>,
) -> Result<Uuid, Failure> {
    let clock = env.clock();
    let end = clock.now() + p.timeouts.bootloader;
    let mut new: Vec<Uuid> = Vec::new();
    let mut settle = 0;
    let failed_query = |e: String| {
        Failure::failed(
            Message::error(format!(
                "the Katapult query on {iface} failed ({e}) after {name} was asked to reset: nothing was written"
            ))
            .help(by_uuid_help(iface)),
        )
    };
    loop {
        let r = can::query(q, &clock, crate::katapult::assumed::CAN_QUERY_WAIT)
            .map_err(failed_query)?;
        for u in r.nodes {
            if !before.contains(&u) && !new.contains(&u) {
                new.push(u);
            }
        }
        if !new.is_empty() {
            settle += 1;
            if settle > SETTLE_QUERIES {
                break;
            }
        } else if env.interrupted() {
            return Err(in_bootloader(
                Message::error(format!(
                    "interrupted while waiting for {name}'s bootloader: nothing was written"
                ))
                .detail("its old image is intact; it waits in Katapult (power-cycle to start the old image) or runs the old image")
                .help(by_uuid_help(iface))
                .list(
                    format!("Katapult nodes on {iface}"),
                    before.iter().map(uuid_hex).collect(),
                ),
            ));
        } else if clock.now() >= end {
            return Err(Failure::failed(
                Message::error(format!(
                    "no new Katapult node answered on {iface} within {} s after {name} was asked to reset: nothing was written",
                    p.timeouts.bootloader.as_secs()
                ))
                .detail(format!(
                    "{name} is probably running its old image (the reset did not reach Katapult; a power cycle starts it), \
                     or its Katapult runs at another bit rate"
                ))
                .help(by_uuid_help(iface))
                .list(
                    format!("Katapult nodes on {iface} (all there before the reset)"),
                    before.iter().map(uuid_hex).collect(),
                ),
            ));
        }
        clock.sleep(p.timeouts.poll);
    }
    let uuid = match new.as_slice() {
        [u] => *u,
        many => {
            return Err(in_bootloader(
                Message::error(format!(
                    "{} new Katapult nodes answered on {iface} after {name} was asked to reset: which one is {name} cannot be told, nothing was written",
                    many.len()
                ))
                .help(by_uuid_help(iface))
                .list(
                    format!("new Katapult nodes on {iface}"),
                    many.iter().map(uuid_hex).collect(),
                ),
            ));
        }
    };
    let got = kiseki_proto::identity::chip_suffix_of_katapult_uuid(&uuid);
    if let Some((id, want)) = suffix_of
        && got != *want
    {
        return Err(in_bootloader(
            Message::error(format!(
                "the one new Katapult node on {iface}, {}, does not start with the chip suffix of `{id}` ({}): it is not {name}, nothing was written to it",
                uuid_hex(&uuid),
                String::from_utf8_lossy(want)
            ))
            .detail(format!("{name} may be waiting in Katapult under a UUID that did not answer, or still runs its old image"))
            .help(by_uuid_help(iface))
            .list(
                format!("Katapult nodes on {iface}"),
                before.iter().chain([&uuid]).map(uuid_hex).collect(),
            ),
        ));
    }
    // A chip-suffixed image comes back under the suffix this node's UUID
    // gives: the wrong board is refused before anything is written.
    crate::chip_suffix_mismatch(
        &p.target,
        Some(got),
        &format!("the new Katapult node {}", uuid_hex(&uuid)),
    )
    .map_err(|f| in_bootloader((*f.message).detail(recover(iface, &uuid))))?;
    env.line(&format!("Found new Katapult node {}", uuid_hex(&uuid)));
    if suffix_of.is_none() {
        // Nothing checks this node (user decision 2026-12-16): the user
        // says whether it is the board; no flag answers it.
        env.gap();
        env.notice(&format!(
            "Nothing checks that {} is {name}: its image has no chip-id message and its id no chip suffix. \
             A board's Katapult UUID is listed by the Katapult query while it waits; check it against {name}'s",
            uuid_hex(&uuid)
        ));
        if !env.interactive()
            || !env.confirm(&format!("Is Katapult node {} {name}?", uuid_hex(&uuid)))
        {
            return Err(in_bootloader(
                Message::error(format!(
                    "not confirmed that Katapult node {} is {name}: nothing was written",
                    uuid_hex(&uuid)
                ))
                .detail(format!(
                    "{name} may be waiting in Katapult (power-cycle to start its old image), and so may {}",
                    uuid_hex(&uuid)
                ))
                .help(by_uuid_help(iface))
                .list(
                    format!("Katapult nodes on {iface}"),
                    before.iter().chain([&uuid]).map(uuid_hex).collect(),
                ),
            ));
        }
    }
    Ok(uuid)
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
        .help(
            "a board already waiting in Katapult, or running Klipper with no Klipper host running for it, is written only when \
             named: --katapult-uuid <its UUID>",
        )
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
    other: bool,
) -> Result<(), Failure> {
    let clock = env.clock();
    let end = clock.now() + p.timeouts.bootloader;
    let mut seen: Vec<Uuid> = Vec::new();
    let mut roms: Vec<String> = Vec::new();
    loop {
        if other {
            crate::klipper::note_rom_loaders(env, &mut roms);
        }
        // Decision 9: a board running another firmware (Klipper) that was
        // asked to reboot and is not found in Katapult (the query failed,
        // an interrupt, the wait over) may be in its ROM loader now.
        let r = can::query(q, &clock, crate::katapult::assumed::CAN_QUERY_WAIT).map_err(|e| {
            let m = Message::error(format!(
                "the Katapult query on {iface} failed ({e}) after {name} was asked to reset: nothing was written"
            ));
            Failure::failed(if other {
                crate::klipper::not_in_katapult(m, &roms, false)
                    .detail("or it waits in Katapult (power-cycling starts its firmware again)")
                        .detail(recover(iface, uuid))
            } else {
                m.detail(recover(iface, uuid))
            })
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
            let m = Message::error(format!(
                "interrupted while waiting for {name}'s bootloader: nothing was written"
            ));
            if other {
                return Err(Failure::failed(
                    crate::klipper::not_in_katapult(m, &roms, false)
                        .detail("or it waits in Katapult (power-cycling starts its firmware again)")
                        .detail(recover(iface, uuid)),
                ));
            }
            return Err(in_bootloader(
                m.detail("its old image is intact; it waits in Katapult (power-cycle to start the old image) or runs the old image")
                    .detail(recover(iface, uuid)),
            ));
        }
        if clock.now() >= end && other {
            // What a CAN Klipper board does without Katapult is not in the
            // extracted facts.
            let m = Message::error(format!(
                "Katapult UUID {}: no answer on {iface} within {} s, nothing was written",
                uuid_hex(uuid),
                p.timeouts.bootloader.as_secs()
            ));
            let m = crate::klipper::not_in_katapult(m, &roms, false);
            return Err(Failure::failed(
                m.detail("or its Katapult runs at another bit rate (it is not heard), or it restarted its firmware")
                    .help("install Katapult (docs/user/05-flashing.md \"Installing Katapult\"), built for this bus's bit rate")
                    .list(
                        format!("Katapult nodes on {iface}"),
                        seen.iter().map(uuid_hex).collect(),
                    ),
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
#[allow(clippy::too_many_arguments)]
fn session_write(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    iface: &str,
    uuid: &Uuid,
    img: &[u8],
    ran: &Ran,
    uid_hash: Option<u64>,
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
    let origin = Origin {
        ran: ran.clone(),
        link: LinkRec::Can {
            interface: iface.to_string(),
            katapult_uuid: uuid_hex(uuid),
        },
        uid_hash,
    };
    write_session(p, env, name, c, img, &at, &again, &origin)
}

/// The come-back check after a backup on CAN: a board that ran Kiseki
/// comes back as it ran (its id, build hash and image id); one that ran
/// another firmware answers the Katapult query as that firmware's node
/// again; one found waiting (`unknown`) is looked for the same way, and
/// not finding it is a notice only.
fn come_back_backup(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    iface: &str,
    uuid: &Uuid,
    ran: &Ran,
) -> Result<String, Failure> {
    // A restore: what the record says ran.
    let ran = &crate::restore::expected_ran(p, ran);
    let r = match ran {
        Ran::Kiseki {
            device_id,
            build_hash,
            image_id,
        } => {
            let q = crate::backup::as_it_ran(p, device_id, *build_hash, *image_id);
            come_back(&q, env, name, iface, None)
        }
        _ => come_back_other(
            p,
            env,
            name,
            iface,
            uuid,
            matches!(ran, Ran::Unknown { .. }),
        ),
    };
    crate::backup::finish(p, name, r)
}

/// The Katapult query until `uuid` answers as another firmware's node, at
/// most `timeouts.come_back`. `weak`: not seeing it is a notice, not a
/// failure (what the board ran is not known).
fn come_back_other(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    iface: &str,
    uuid: &Uuid,
    weak: bool,
) -> Result<String, Failure> {
    let hex = uuid_hex(uuid);
    let clock = env.clock();
    let end = clock.now() + p.timeouts.come_back;
    let mut last = String::from("no answer");
    loop {
        match env
            .can_port(iface, &[(can::ADMIN_REPLY_ID, 0x7ff)])
            .and_then(|mut q| can::query(&mut q, &clock, crate::katapult::assumed::CAN_QUERY_WAIT))
        {
            Ok(r) if r.others.contains(uuid) => {
                return Ok(format!(
                    "{hex} answers on {iface} as another firmware's node again; what it runs is not checked further"
                ));
            }
            Ok(_) => {}
            Err(e) => last = format!("the query failed: {e}"),
        }
        if clock.now() >= end || env.interrupted() {
            break;
        }
        clock.sleep(p.timeouts.poll);
    }
    let secs = p.timeouts.come_back.as_secs();
    if weak {
        env.notice(&format!(
            "{hex} did not answer the Katapult query as another firmware within {secs} s ({last}): what {name} runs now \
             (Kiseki, another firmware held by its host, or Katapult still) is not checked"
        ));
        return Ok("Its firmware should start (not checked)".into());
    }
    let (heading, nodes) = waiting(env, iface);
    Err(Failure::failed(
        Message::error(format!(
            "{hex} did not answer on {iface} as another firmware {} ({last})",
            if env.interrupted() {
                "before the wait was interrupted".to_string()
            } else {
                format!("within {secs} s")
            }
        ))
        .detail(format!(
            "nothing was written to {name}; it may wait in Katapult (power-cycle it to start its firmware), or a host of its own holds it again"
        ))
        .list(heading, nodes),
    ))
}

/// The id of the first frame on one of `ids` that `port` receives within
/// `wait`.
fn traffic_on(
    port: &mut Box<dyn can::CanPort>,
    clock: &Clock,
    wait: std::time::Duration,
    ids: &[u32],
) -> Result<Option<u32>, String> {
    let end = clock.now() + wait;
    loop {
        let left = end.saturating_duration_since(clock.now());
        match port.recv(left)? {
            Some(f) if ids.contains(&f.id) => return Ok(Some(f.id)),
            Some(_) if !left.is_zero() => {}
            _ => return Ok(None),
        }
    }
}

/// The question of an unchecked identity on the `--katapult-uuid` path.
const UNCHECKED_UUID: &str = "which board answers to that UUID is not known, only its chip family and application start, after CONNECT";

/// How the node named by `--katapult-uuid` answered the query before the
/// question.
enum Answer {
    /// As a Katapult node without an id.
    Katapult,
    /// As another firmware's (Klipper's) node without an id (K-925).
    Other,
    /// Not at all: a Katapult node still holding an id (an interrupted
    /// run), a node another firmware's host holds, or no such node.
    Silent,
}

/// A board named by `--katapult-uuid`: waiting in Katapult, or running
/// another firmware (Klipper) with no host of its own attached, which is
/// asked to reboot into Katapult first (K-925).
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
    // One query before the question: how the named node answers. Only the
    // query is sent; a failed one leaves it unknown (silent). Meanwhile,
    // and for one more query wait, the ids of node 128 are watched: every
    // path below sends the set-id for 128 and then talks on them, so
    // traffic there (another node using them, perhaps one a running
    // Klipper host drives) refuses the run before anything else is sent.
    let clock = env.clock();
    let wait = crate::katapult::assumed::CAN_QUERY_WAIT;
    let (tx, rx) = can::node_ids(NODE_ID);
    let mut watch = env
        .can_port(iface, &[(tx, 0x7ff), (rx, 0x7ff)])
        .map_err(|e| Failure::refused(format!("{name}: {e}: nothing was sent")))?;
    let seen = env
        .can_port(iface, &[(can::ADMIN_REPLY_ID, 0x7ff)])
        .and_then(|mut q| can::query(&mut q, &clock, wait))
        .ok();
    let busy = traffic_on(&mut watch, &clock, wait, &[tx, rx]).map_err(|e| {
        Failure::refused(format!(
            "{name}: watching {iface} failed ({e}): nothing was sent but the Katapult query"
        ))
    })?;
    if let Some(id) = busy {
        return Err(Failure::refused(
            Message::error(format!(
                "{name}: frames on {id:#05x} on {iface}, an id of the node id {NODE_ID} this tool gives the board: another node \
                 uses it, perhaps a board a running Klipper host drives; nothing was sent but the Katapult query"
            ))
            .help("stop every Klipper host on this bus and power-cycle its boards, then run this again"),
        ));
    }
    drop(watch);
    let answer = match &seen {
        Some(r) if r.nodes.contains(&uuid) => Answer::Katapult,
        Some(r) if r.others.contains(&uuid) => Answer::Other,
        _ => Answer::Silent,
    };
    if let Answer::Other = answer {
        return from_other_firmware(p, env, name, iface, uuid, img);
    }
    env.gap();
    env.notice(&crate::backup::directly(p));
    crate::backup::before_reset(p, env)?;
    confirm::ask(
        env,
        p.request.yes,
        true,
        &format!("--katapult-uuid {hex}"),
        name,
        UNCHECKED_UUID,
    )?;
    env.hold_interrupts(true);
    let r = (|| {
        // Informational: an unassigned node answers the query; one that
        // still holds an id (an interrupted run) does not, and the set-id
        // below reaches it either way.
        if seen.is_some() {
            env.gap();
            if let Answer::Katapult = answer {
                env.line(&format!("Katapult UUID {hex} answers on {iface}"));
            } else {
                env.notice(&format!("Katapult UUID {hex}: setting node id"));
            }
        }
        let ran = Ran::Unknown {
            evidence: "already waiting in Katapult".into(),
        };
        session_write(p, env, name, iface, &uuid, img, &ran, None).map_err(|mut f| {
            if f.message.to_string().contains("does not answer GET_CANBUS_ID") {
                let (heading, nodes) = waiting(env, iface);
                f = Failure::refused_written(
                    Message::error(format!(
                        "Katapult UUID {hex}: no answer on {iface}, nothing was written"
                    ))
                    .help("check the UUID, that the board waits in Katapult, and that Katapult runs at the bus's bit rate")
                    .help(
                        "a board running Klipper is not asked to reboot while it does not answer the Katapult query: a Klipper host \
                         may hold it (have given it a node id) and drive it. Stop that host and power-cycle the board, \
                         then run this again: a board that answers as Klipper is asked to reboot into Katapult",
                    )
                    .list(heading, nodes),
                );
            }
            f
        })?;
        if p.request.no_image() {
            return come_back_backup(p, env, name, iface, &uuid, &ran);
        }
        come_back(p, env, name, iface, None)
    })();
    env.hold_interrupts(false);
    r
}

/// The node named by `--katapult-uuid` runs another firmware (Klipper)
/// and answers the query, which is assumed (not verified, hardware test
/// 419) to mean no host of its own holds it (K-925): its state is
/// unknown, the confirmation names that no Klipper host may run for it,
/// and its identity is unchecked (both confirmed as
/// elsewhere: a terminal, or `--katapult-uuid ... --yes
/// --accept-unknown-state`); right before the request the query must still
/// show it so; then `[0x02, uuid]`, the wait for Katapult under that UUID,
/// the write and the come-back check.
fn from_other_firmware(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    iface: &str,
    uuid: Uuid,
    img: &[u8],
) -> Result<String, Failure> {
    let hex = uuid_hex(&uuid);
    let naming = format!("--katapult-uuid {hex}");
    env.gap();
    env.notice(&format!(
        "UUID {hex} answers on {iface} as another firmware (Klipper): it is asked to reboot into Katapult, then {}. \
         Make sure no Klipper host runs for this board: rebooting it ends what it is doing (that such a board does not \
         answer the query is assumed, not verified)",
        if p.request.backup.is_some() { "read" } else { "written" }
    ));
    crate::backup::before_reset(p, env)?;
    let req = &p.request;
    if !env.interactive() && !(req.yes && req.accept_unknown_state) {
        return Err(Failure::refused(
            Message::error(format!(
                "{name}: it runs another firmware, so its state is unknown, no Klipper host may run for it, and which board \
                 answers to UUID {hex} is not checked, and there is no terminal to ask: nothing was sent to it"
            ))
            .help(format!(
                "run it on a terminal, or, once no Klipper host runs for this board and the axes are supported, with {naming} --yes \
                 --accept-unknown-state"
            )),
        ));
    }
    let (reasons, _) = check_known(
        p,
        env,
        name,
        &Known::Unknown(
            "it runs another firmware (Klipper), whose state this tool cannot read; make sure no Klipper host runs for \
             this board: rebooting it ends what it is doing"
                .into(),
        ),
    )?;
    let identity = confirm::decide(env, req.yes, true, &naming, name, UNCHECKED_UUID)?;
    crate::flow::stop_if_interrupted(env, name)?;
    if !reasons.is_empty() || identity == confirm::Unchecked::Ask {
        env.gap();
        for c in &reasons {
            env.notice(c);
        }
        if !confirm::go_ahead(env) {
            return Err(Failure::refused("not confirmed"));
        }
    }
    let clock = env.clock();
    let mut q = env
        .can_port(iface, &[(can::ADMIN_REPLY_ID, 0x7ff)])
        .map_err(|e| Failure::refused(format!("{name}: {e}")))?;
    env.hold_interrupts(true);
    let r = (|| {
        // Again right before the request: a host of its own may have taken
        // it while the question waited.
        let now =
            can::query(&mut q, &clock, crate::katapult::assumed::CAN_QUERY_WAIT).map_err(|e| {
                Failure::refused(format!(
                    "{name}: the Katapult query on {iface} failed ({e}): nothing was sent to it"
                ))
            })?;
        if now.nodes.contains(&uuid) {
            env.line(&format!("Katapult UUID {hex} answers on {iface}"));
        } else if now.others.contains(&uuid) {
            can::reboot_other(&mut q, &uuid).map_err(|e| {
                Failure::refused(format!(
                    "{name}: the reboot request on {iface} could not be sent ({e})"
                ))
            })?;
            env.gap();
            env.line(&format!("Asked {hex} to reboot into Katapult..."));
            wait_for_node(p, env, name, iface, &uuid, &mut q, true)?;
        } else {
            return Err(Failure::refused(
                Message::error(format!(
                    "UUID {hex} no longer answers the Katapult query on {iface}: nothing was sent to it"
                ))
                .help("a Klipper host may have taken it meanwhile: stop that host and power-cycle the board, then run this again"),
            ));
        }
        drop(q);
        let ran = Ran::Klipper {
            evidence: "can query reply: another firmware".into(),
            version: None,
            mcu: None,
        };
        session_write(p, env, name, iface, &uuid, img, &ran, None)?;
        if p.request.no_image() {
            return come_back_backup(p, env, name, iface, &uuid, &ran);
        }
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
                    if let Some(r) = crate::flow::schema_only_differs(p, name, &new_id, ident) {
                        env.notice(&r?);
                        return Ok(format!("Device is ready as '{new_id}'"));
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
                    crate::flow::image_id_check(p, env, name, ident.image_id)?;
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
    let (heading, nodes) = waiting(env, iface);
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
            "check `ks-device devices --can {iface}`; to flash again while it waits in Katapult, run with \
             --katapult-uuid <its UUID>: the Katapult nodes waiting on {iface} are listed below"
        ))
        .list(heading, nodes),
    ))
}
