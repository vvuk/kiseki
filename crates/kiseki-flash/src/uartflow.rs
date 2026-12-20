// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `katapult` method on a UART link (a board wired to its host's
//! serial port, such as the Sovol SV06 ACE main board on the printer's
//! `/dev/ttyS1`).
//!
//! Katapult speaks the same flash protocol over a UART as over USB serial
//! (`docs/katapult-interface.md`); its UART runs at the rate Katapult was
//! built for. The port is the config's `link "uart" path=` (or `--port`),
//! opened at the link's `baud=` for the running image (Identify, state,
//! bootloader request) and the come-back check, and at Katapult's rate (the
//! board file's `bootloader "katapult" baud=`, else the link's) for every
//! CONNECT and the write session. A UART neither re-enumerates nor has a
//! 1200-baud touch, so:
//!
//! - the port is held (its serial lock, with the identity locks) for the
//!   whole run: a daemon that uses it refuses the run;
//! - Katapult is looked for first, by its own protocol: a CONNECT with a
//!   short wait. A board waiting in Katapult (after an interrupted flash, a
//!   double reset, an empty application) answers it and is written directly,
//!   its identity unchecked (the shared rule, `confirm.rs`);
//! - otherwise the running Kiseki image is Identified, its state read and
//!   checked as on USB, and asked into Katapult with the frozen
//!   `kiseki/bootloader/enter`; the same port is then reopened as a raw
//!   byte port and CONNECT is sent until Katapult answers (bounded);
//! - a port that answers neither (another firmware, or other baud rates)
//!   is refused with nothing sent but the two requests: there is no touch
//!   to reset it.
//!
//! The write is slice 2's session (`katflow::write_session`); the come-back
//! check Identifies the board on the same port until it answers with this
//! run's id and build hash.
//!
//! A UART has no session signal (K-994): a host that just stopped leaves
//! its session on the device until the device's host-loss timeout. The
//! reads before the flash never restart that timer, so drivers the old
//! host left enabled are refused as on USB, and released by that timeout.

use crate::backup::{LinkRec, Origin, Ran};
use crate::env::{EnterError, Env, Session};
use crate::flow::{
    Known, came_back_as, check_known, held_by_another, identity_claims, owned, prechecked,
    stop_if_interrupted,
};
use crate::katapult::client::{Client, KError, Port, Retry};
use crate::katflow::{confirm_reset, in_bootloader, layout_note, unconfirmable, write_session};
use crate::{Failure, Finding, FlashPlan, Method, Request, Target};
use kiseki_link::owner::{self, Claim};
use kiseki_proto::SCHEMA_HASH;
use kiseki_term::Message;
use std::time::Duration;

/// The baud rate of a UART link without `baud=`.
pub const DEFAULT_BAUD: u32 = kiseki_board::build_options::UART_BAUD_DEFAULT;

/// The Katapult probe before anything Kiseki is sent: CONNECT, one resend,
/// about 1 s in all. Katapult answers within milliseconds; a running Kiseki
/// image drops the bytes as malformed frames of its own framing (three per
/// probe in its dropped-frame count).
const PROBE: Retry = Retry {
    reply_timeout: Duration::from_millis(300),
    attempts: 2,
    busy_pause: Duration::from_millis(50),
    stall_bound: Duration::from_secs(1),
};

/// The first wait of the CONNECTs sent after the bootloader request, until
/// Katapult answers (resends spaced up to 4 times this, within
/// `timeouts.bootloader`).
const AFTER_RESET_WAIT: Duration = Duration::from_millis(250);

/// The plan for Katapult on a UART (called by [`crate::plan`]).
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
    if request.dead_board || request.probe.is_some() {
        return Err(Failure::refused(
            "--dead-board and --probe are for the probe-rs method: Katapult on a UART is reached through the \
             running image, or found waiting on the port",
        ));
    }
    if request.usb_path.is_some() || request.uf2_dir.is_some() {
        return Err(Failure::refused(
            "--usb-path and --uf2-dir are for the rp2040-rom method (an RP2040 in its ROM bootloader)",
        ));
    }
    let Some(path) = request.port.clone().or_else(|| target.config_path.clone()) else {
        return Err(Failure::refused(
            Message::error(format!("{who}: no serial port for its UART link")).help(
                "name it in the config (`link \"uart\" path=\"/dev/ttyS1\"`) or with --port TTY",
            ),
        ));
    };
    let new_id = target.id.clone();
    Ok(FlashPlan {
        target,
        request,
        method,
        why,
        finding: Finding::Port(path),
        new_id,
        timeouts: crate::Timeouts::default(),
        image_id: None,
    })
}

/// The two rates the port is opened at.
#[derive(Clone, Copy)]
struct Rates {
    /// The link's `baud=`: the running image and the come-back check.
    link: u32,
    /// Katapult's: every CONNECT and the write session.
    katapult: u32,
    /// Katapult's rate is the board file's `bootloader "katapult" baud=`
    /// (else the link's).
    katapult_own: bool,
}

impl Rates {
    /// `{path} at {link} baud`, and Katapult's rate where it differs.
    fn port(&self, path: &str) -> String {
        if self.link == self.katapult {
            format!("{path} at {} baud", self.link)
        } else {
            format!(
                "{path} at {} baud, Katapult at {} baud",
                self.link, self.katapult
            )
        }
    }

    /// Where Katapult's rate comes from, for messages.
    fn katapult_source(&self) -> &'static str {
        if self.katapult_own {
            "the board file's `bootloader \"katapult\" baud=`"
        } else {
            "the link's `baud=`, as the board file's `bootloader \"katapult\"` names no `baud=`"
        }
    }
}

/// The rates of a plan.
fn rates(p: &FlashPlan) -> Rates {
    let link = p.target.uart_baud.unwrap_or(DEFAULT_BAUD);
    Rates {
        link,
        katapult: p.target.katapult_baud.unwrap_or(link),
        katapult_own: p.target.katapult_baud.is_some(),
    }
}

/// The port of a UART plan.
fn port_of(p: &FlashPlan) -> &str {
    match &p.finding {
        Finding::Port(path) => path,
        _ => "?",
    }
}

/// `--dry-run` for Katapult on a UART.
pub(crate) fn describe(p: &FlashPlan) -> String {
    let t = &p.target;
    let path = port_of(p);
    let r = rates(p);
    let mut s = String::new();
    let mut line = |l: String| {
        s.push_str(&l);
        s.push('\n');
    };
    line(format!("flash plan for {}:", p.name()));
    line(format!("  method        katapult over UART ({})", p.why));
    line(if r.katapult_own {
        format!(
            "  port          {path} at {} baud (the link's baud=); Katapult at {} baud (the board file's bootloader \"katapult\" baud=)",
            r.link, r.katapult
        )
    } else {
        format!(
            "  port          {path} at {} baud (the link's baud=; Katapult runs the same rate, the board file's bootloader \"katapult\" names no baud=)",
            r.link
        )
    });
    line(format!(
        "  image         {} (build hash {:#018x}) as raw bytes from {:#010x} (must start there and end before {:#010x})",
        t.elf.display(),
        t.build_hash,
        t.app_start,
        t.flash_end
    ));
    let mut locks = vec![format!("serial port {path}")];
    locks.extend(identity_claims(p).iter().map(|c| match c {
        Claim::UsbId(i) => format!("device id `{i}`"),
        c => format!("{c:?}"),
    }));
    line(format!(
        "  lock          {} for the whole run (refused while a daemon or another session owns them: stop the daemon first)",
        locks.join(", ")
    ));
    line(format!(
        "  find          CONNECT on {path} at {} baud: a Katapult that answers is written directly (identity not checked: \
         --port with --yes, else a terminal question, else refused); otherwise Identify of the Kiseki image at {} baud{}",
        r.katapult,
        r.link,
        p.new_id
            .as_ref()
            .map(|i| format!(
                " (`{i}`{})",
                t.previous_id
                    .as_ref()
                    .map(|pr| format!(" or `{pr}`"))
                    .unwrap_or_default()
            ))
            .unwrap_or_default()
    ));
    line(
        "                neither answers: refused (a UART has no 1200-baud touch; enter Katapult by hand and run again)"
            .into(),
    );
    line(crate::firmware_change_line(&p.request));
    line("  check         Identify; on a matching schema (reads only, none restarts the board's host-loss timer): motors' enable and stream state".into());
    line("                moving: refused".into());
    line(format!(
        "                driver enabled: {}",
        if p.request.force_release {
            "proceed after the warning (--force-release)"
        } else {
            "refused (--force-release proceeds after the warning); a host that crashed or was killed leaves them enabled until the host-loss timeout (a clean stop releases them)"
        }
    ));
    line(format!(
        "                state unknown: {}",
        if p.request.accept_unknown_state {
            "proceed after the warning (--accept-unknown-state)"
        } else {
            "asks on a terminal, else refused (--accept-unknown-state)"
        }
    ));
    line("  enter         kiseki/bootloader/enter over the UART link (frozen across schemas); an image that does not know it: refused".into());
    line(format!(
        "  wait          CONNECT on {path} at {} baud until Katapult answers, up to {} s",
        r.katapult,
        p.timeouts.bootloader.as_secs()
    ));
    let also = crate::katflow::same_die(&t.chip);
    line(format!(
        "  connect       CONNECT: application start must be {:#010x}, MCU must name {}{}, block size a multiple of 4 up to {}; else COMPLETE (old image starts) and refused",
        t.app_start,
        t.chip,
        if also.is_empty() {
            String::new()
        } else {
            format!(" (or {})", also.join(", "))
        },
        crate::katflow::MAX_BLOCK
    ));
    line("  write         SEND_BLOCK per block (Katapult erases each page just before writing it), EOF".into());
    line(
        "  verify        REQUEST_BLOCK of every block, compared with the image; then COMPLETE"
            .into(),
    );
    line(format!(
        "  come back     Identify on {path} at {} baud until it answers as `{}` within {} s, build hash {:#018x}",
        r.link,
        p.new_id
            .clone()
            .unwrap_or_else(|| "<the id it answered with before>".into()),
        p.timeouts.come_back.as_secs(),
        t.build_hash
    ));
    line("  interrupt     Ctrl-C/SIGTERM/SIGHUP stop between blocks; the board is left waiting in Katapult (run again: it is found on the port)".into());
    line("  nothing is touched by --dry-run".into());
    s
}

/// Recovery for a board left waiting in Katapult on the UART: a line of its
/// own at the end of a failure.
fn recover(path: &str) -> String {
    format!(
        "recover: run the same command again (a Katapult waiting on {path} is found and written; --port {path} --yes \
         answers its question), or write it through a debug probe (`ks-fw debug-run --dead-board`)"
    )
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
    let path = port_of(p).to_string();
    let r = rates(p);
    // The identity locks and the serial port's, for the whole run: the
    // daemon holds the port's lock while it runs the device, so a running
    // daemon refuses the run and a daemon started meanwhile waits.
    let _locks = owner::claim_all(&identity_claims(p)).map_err(|e| owned(&name, &e))?;
    let _port = env.claim_port(&path).map_err(|e| match e {
        e @ owner::OwnershipError::InUse { .. } => owned(&name, &e),
        e => Failure::refused(
            Message::error(format!("{name}: {e}: nothing was sent"))
                .help("check the config's `link \"uart\" path=` (or --port)"),
        ),
    })?;
    env.heading(&name, &r.port(&path));
    if let Some(client) = probe(env, &name, &path, r.katapult)? {
        if check {
            return Err(Failure::refused(format!(
                "{name} waits in Katapult on {path}: a board already in its bootloader is flashed alone (--device)"
            )));
        }
        return already_in(p, env, &name, &path, r, client, img);
    }
    running(p, env, &name, &path, r, img, check)
}

/// Open the port as a raw byte port to Katapult; a refusal names why.
fn open_raw(
    env: &mut dyn Env,
    name: &str,
    path: &str,
    baud: u32,
) -> Result<Box<dyn Port>, Failure> {
    env.open_katapult_uart(path, baud)
        .map_err(|e| open_failure(name, path, &e))
}

/// The refusal of a port that cannot be opened before anything was sent.
/// A port another process holds: a running Klipper host opens its port
/// exclusively, so that is how one shows.
fn open_failure(name: &str, path: &str, e: &str) -> Failure {
    if held_by_another(e) {
        return crate::klipper::klipper_host_holds(name, path, e);
    }
    Failure::refused(
        Message::error(format!("{name}: {e}: nothing was sent")).help(
            "`Permission denied`: check the `dialout` group (docs/user/05-flashing.md); a login console on the port \
             (serial-getty) must be disabled",
        ),
    )
}

/// The CONNECT probe: `Some` with the session when Katapult answers on the
/// port (the port stays open in it), `None` when nothing answers (the port
/// is closed again).
fn probe(
    env: &mut dyn Env,
    name: &str,
    path: &str,
    baud: u32,
) -> Result<Option<Client<Box<dyn Port>>>, Failure> {
    let port = open_raw(env, name, path, baud)?;
    let mut c = Client::new(port, env.clock());
    c.retry = PROBE;
    match c.connect() {
        Ok(_) => {
            c.retry = Retry::default();
            Ok(Some(c))
        }
        Err(e @ KError::Layout { assumption, .. }) => Err(in_bootloader(
            Message::error(format!(
                "Katapult on {path} does not answer CONNECT as expected ({e})"
            ))
            .detail(format!("nothing was written; {name} waits in Katapult"))
            .detail_opt(layout_note(Some(assumption)))
            .detail(recover(path)),
        )),
        Err(KError::Link(e)) => Err(Failure::refused(format!(
            "{name}: {path}: {e}: nothing was sent but Katapult's CONNECT"
        ))),
        Err(_) => Ok(None),
    }
}

/// A board found waiting in Katapult on the port.
fn already_in(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    path: &str,
    r: Rates,
    client: Client<Box<dyn Port>>,
    img: &[u8],
) -> Result<String, Failure> {
    let new_id = match p.new_id.clone() {
        Some(i) => i,
        None if p.request.no_image() => String::new(),
        None => {
            return Err(Failure::refused(format!(
                "{name}: a Katapult bootloader waits on {path} and the image has no device id: nothing could be checked after the flash"
            )));
        }
    };
    env.notice(&format!("Found a waiting Katapult bootloader on {path}"));
    if p.target.chip_suffix && !p.request.no_image() {
        env.notice(&format!(
            "Chip suffix not checked: whether it gives `{new_id}` is seen only when it comes back"
        ));
    }
    env.gap();
    env.notice(&crate::backup::directly(p));
    crate::backup::before_reset(p, env)?;
    // The identity is not checked: the shared rule (confirm.rs), --port
    // being the naming flag.
    crate::confirm::ask(
        env,
        p.request.yes,
        p.request.port.is_some(),
        &format!("--port {path}"),
        name,
        "only the chip family and the application start are checked, after CONNECT",
    )?;
    env.hold_interrupts(true);
    let origin = origin_of(
        Ran::Unknown {
            evidence: "already waiting in Katapult".into(),
        },
        None,
        path,
        r,
    );
    let res = write_session(
        p,
        env,
        name,
        client,
        img,
        &format!("{path} at {} baud", r.katapult),
        &recover(path),
        &origin,
    )
    .and_then(|()| {
        if p.request.no_image() {
            come_back_backup(p, env, name, path, r, &origin.ran)
        } else {
            come_back(p, env, name, path, r, &new_id)
        }
    });
    env.hold_interrupts(false);
    res
}

/// What a backup records of a board on this UART.
fn origin_of(ran: Ran, uid_hash: Option<u64>, path: &str, r: Rates) -> Origin {
    Origin {
        ran,
        link: LinkRec::Uart {
            path: path.to_string(),
            baud: r.katapult,
        },
        uid_hash,
    }
}

/// The come-back check after a backup on a UART: a board that ran Kiseki
/// comes back as it ran (its id, build hash and image id); otherwise only
/// that Katapult no longer answers CONNECT on the port (a notice says
/// nothing else is checked).
fn come_back_backup(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    path: &str,
    r: Rates,
    ran: &Ran,
) -> Result<String, Failure> {
    // A restore: what the record says ran.
    let ran = &crate::restore::expected_ran(p, ran);
    let res = match ran {
        Ran::Kiseki {
            device_id,
            build_hash,
            image_id,
        } => {
            let q = crate::backup::as_it_ran(p, device_id, *build_hash, *image_id);
            come_back(&q, env, name, path, r, device_id)
        }
        _ => {
            let clock = env.clock();
            let end = clock.now() + p.timeouts.come_back;
            loop {
                clock.sleep(p.timeouts.poll);
                match probe(env, name, path, r.katapult) {
                    Ok(None)
                        if p.request.restore.is_some() && matches!(ran, Ran::Klipper { .. }) =>
                    {
                        break klipper_back(p, env, name, path, r, end);
                    }
                    Ok(None) => {
                        env.notice(&format!(
                            "Katapult no longer answers on {path}: nothing else is checked of what {name} runs"
                        ));
                        break Ok(
                            "Its firmware should have started (only Katapult's absence is checked)"
                                .into(),
                        );
                    }
                    Ok(Some(_)) if clock.now() < end && !env.interrupted() => {}
                    Ok(Some(_)) => {
                        break Err(Failure::failed(
                            Message::error(format!(
                                "Katapult still answers on {path} {}",
                                if env.interrupted() {
                                    "when the wait was interrupted".to_string()
                                } else {
                                    format!("{} s after COMPLETE", p.timeouts.come_back.as_secs())
                                }
                            ))
                            .detail(format!(
                                "nothing was written to {name}; power-cycle it to start its firmware"
                            )),
                        ));
                    }
                    Err(f) => break Err(f),
                }
            }
        }
    };
    crate::backup::finish(p, name, res)
}

/// The come-back check of a restored Klipper image on a UART, once
/// Katapult no longer answers: Klipper's `identify` (nothing else is sent)
/// at `--klipper-baud` (default the link's rate) until it answers, until
/// `end`.
fn klipper_back(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    path: &str,
    r: Rates,
    end: std::time::Instant,
) -> Result<String, Failure> {
    let kb = p.request.klipper_baud.unwrap_or(r.link);
    let clock = env.clock();
    loop {
        let last = match env.open_klipper(path, kb) {
            Ok(mut port) => {
                let left = end
                    .saturating_duration_since(clock.now())
                    .max(p.timeouts.poll);
                let res = crate::klipper::identify(&mut port, &clock, left);
                drop(port);
                match res {
                    Ok(d) => {
                        return Ok(format!(
                            "{name} answers Klipper's identify on {path} at {kb} baud: app {}, version {}",
                            d.app.as_deref().unwrap_or("(none)"),
                            d.version.as_deref().unwrap_or("(none)")
                        ));
                    }
                    Err(e) => e.to_string(),
                }
            }
            Err(e) => e,
        };
        if clock.now() >= end || env.interrupted() {
            return Err(Failure::failed(
                Message::error(format!(
                    "{name} did not answer Klipper's identify on {path} at {kb} baud {} ({last})",
                    if env.interrupted() {
                        "before the wait was interrupted".to_string()
                    } else {
                        format!("within {} s of COMPLETE", p.timeouts.come_back.as_secs())
                    }
                ))
                .detail("Katapult no longer answers there; the restored image may run at another rate (--klipper-baud), or not have started")
                .help("power-cycle it and check it with its Klipper host"),
            ));
        }
        clock.sleep(p.timeouts.poll);
    }
}

/// A board that does not answer as Katapult: the Kiseki image on it is
/// checked, then asked into Katapult.
fn running(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    path: &str,
    r: Rates,
    img: &[u8],
    check: bool,
) -> Result<String, Failure> {
    let t = &p.target;
    let req = &p.request;
    let mut s = env
        .open_uart(path, r.link)
        .map_err(|e| open_failure(name, path, &e))?;
    let ident = match s.identify() {
        Ok(i) => i,
        Err(e) => {
            // Neither Katapult nor Kiseki: Klipper's identify at
            // --klipper-baud (slice 4), nothing else is sent to it.
            drop(s);
            let kb = p.request.klipper_baud.unwrap_or(r.link);
            if let Some(d) = crate::klipper::ask_identify(p, env, name, path, kb, Some(kb))? {
                return from_klipper(p, env, name, path, r, kb, &d, img, check);
            }
            return Err(neither(name, path, r, kb, &e));
        }
    };
    let got = ident.device_id.to_string();
    if let Some(id) = &t.id
        && got != *id
        && t.previous_id.as_deref() != Some(got.as_str())
    {
        return Err(Failure::refused(format!(
            "the device on {path} is `{got}`, not {name} (`{id}`{})",
            t.previous_id
                .as_ref()
                .map(|pr| format!(" or `{pr}`"))
                .unwrap_or_default()
        )));
    }
    let l = format!(
        "Found Kiseki image `{got}`, build hash {}",
        kiseki_term::bold(format!("{:#018x}", ident.build_hash))
    );
    env.line(&l);
    match crate::firmware_change(
        t.build_hash,
        "the image is for",
        &t.board,
        ident.build_hash,
        "the board runs",
        req,
    ) {
        // A backup writes no image.
        _ if req.no_image() => {}
        Ok(Some(n)) => env.notice(&n),
        Ok(None) => {}
        Err(why) => return Err(Failure::refused((*why).prefixed(name))),
    }
    let known = if ident.schema_hash == SCHEMA_HASH {
        match s.read_state() {
            Ok(st) => Known::State(st),
            Err(e) => Known::Unknown(format!("its state could not be read ({e})")),
        }
    } else {
        Known::Unknown(format!(
            "its image has another schema ({:#018x}, this host {SCHEMA_HASH:#018x}): its state cannot be read",
            ident.schema_hash
        ))
    };
    let new_id = p.new_id.clone().unwrap_or_else(|| got.clone());
    let (reasons, _) = check_known(p, env, name, &known)?;
    // A restore: the chip id's hash against the record's.
    crate::restore::check_before(
        p,
        match &known {
            Known::State(st) => st.uid_hash,
            Known::Unknown(_) => None,
        },
        None,
        None,
    )?;
    if check {
        unconfirmable(env, name, &reasons)?;
        return Ok(prechecked(name));
    }
    // Before the notice that says the reset is about to happen (K-776).
    stop_if_interrupted(env, name)?;
    env.gap();
    env.notice(&format!(
        "Resetting into Katapult {}",
        crate::backup::purpose(p, img)
    ));
    confirm_reset(p, env, name, &reasons)?;
    let origin = origin_of(
        Ran::Kiseki {
            device_id: got.clone(),
            build_hash: ident.build_hash,
            image_id: ident.image_id,
        },
        match &known {
            Known::State(st) => st.uid_hash,
            Known::Unknown(_) => None,
        },
        path,
        r,
    );
    env.hold_interrupts(true);
    let res = reset_and_write(p, env, name, path, r, s, img, &new_id, &origin);
    env.hold_interrupts(false);
    res
}

/// Slice 4: the port holds a board running Klipper for this chip at `kb`
/// baud (checked by [`crate::klipper::ask_identify`]). Its state is
/// unknown and its identity unchecked beyond the chip family: confirmed on
/// a terminal, or by `--yes --accept-unknown-state`. Then `0x7E` and
/// Klipper's 32-byte bootloader request at `kb`, the port reopened at
/// Katapult's rate, CONNECT until Katapult answers, and the session (the
/// backup, the write, the come-back check).
#[allow(clippy::too_many_arguments)]
fn from_klipper(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    path: &str,
    r: Rates,
    kb: u32,
    d: &crate::klipper::Dictionary,
    img: &[u8],
    check: bool,
) -> Result<String, Failure> {
    let req = &p.request;
    let (reasons, _) = check_known(
        p,
        env,
        name,
        &Known::Unknown(
            "it runs Klipper, whose state this tool cannot read; make sure no Klipper host runs for this board: the \
             request resets it whatever it is doing"
                .into(),
        ),
    )?;
    if check {
        unconfirmable(env, name, &reasons)?;
        // The backup's directory, as before the request below.
        crate::backup::check_dir(p)?;
        return Ok(prechecked(name));
    }
    if !env.interactive() && !(req.yes && req.accept_unknown_state) {
        return Err(Failure::refused(
            Message::error(format!(
                "{name}: {path} runs Klipper, so its state is unknown, no Klipper host may run for it, Katapult must be \
                 installed, and which board this is is checked only by its chip family, and there is no terminal to ask: \
                 nothing was sent but identify"
            ))
            .help(
                "run it on a terminal, or, once no Klipper host runs for this board, Katapult is installed and the axes are \
                 supported, with --yes --accept-unknown-state",
            ),
        ));
    }
    stop_if_interrupted(env, name)?;
    env.gap();
    let how = format!("Klipper's bootloader request at {kb} baud");
    let at = format!(" and its UART at {} baud", r.katapult);
    for l in crate::klipper::confirm_lines(p, path, d, &how, &at) {
        env.notice(&l);
    }
    env.notice(&format!(
        "Resetting into Katapult {}",
        crate::backup::purpose(p, img)
    ));
    crate::backup::before_reset(p, env)?;
    // Unknown state and an identity checked only by the chip family: one
    // question on a terminal (asked even after --yes alone), none after
    // --yes --accept-unknown-state.
    if env.interactive() && !(req.yes && req.accept_unknown_state) {
        env.gap();
        for c in &reasons {
            env.notice(c);
        }
        if !crate::confirm::go_ahead(env) {
            return Err(Failure::refused("not confirmed"));
        }
    } else {
        confirm_reset(p, env, name, &reasons)?;
    }
    let origin = origin_of(
        Ran::Klipper {
            evidence: format!("{path} answers Klipper's identify at {kb} baud: app Klipper"),
            version: d.version.clone(),
            mcu: d.mcu.clone(),
        },
        None,
        path,
        r,
    );
    let new_id = p.new_id.clone().unwrap_or_default();
    env.hold_interrupts(true);
    let res = (|| {
        let mut port = env.open_klipper(path, kb).map_err(|e| {
            if held_by_another(&e) {
                crate::klipper::klipper_host_holds(name, path, &e)
            } else {
                Failure::refused(format!("{name}: {e}: nothing was sent but identify"))
            }
        })?;
        let sent = port
            .send(&[crate::klipper::SYNC], AFTER_RESET_WAIT)
            .and_then(|()| port.send(&crate::klipper::BOOTLOADER_REQUEST, AFTER_RESET_WAIT));
        drop(port);
        if let Err(crate::katapult::client::SendError::Link(e)) = sent {
            return Err(Failure::failed(
                Message::error(format!(
                    "{name}: Klipper's bootloader request on {path} failed ({e}): nothing was written"
                ))
                .detail("it may have reached the board: if Katapult does not answer, switch the board's power off"),
            ));
        }
        env.gap();
        env.line(&format!(
            "Sent Klipper's bootloader request on {path} at {kb} baud"
        ));
        let c = wait_for_katapult(p, env, name, path, r, true)?;
        write_session(
            p,
            env,
            name,
            c,
            img,
            &format!("{path} at {} baud", r.katapult),
            &recover(path),
            &origin,
        )?;
        if p.request.no_image() {
            return come_back_backup(p, env, name, path, r, &origin.ran);
        }
        come_back(p, env, name, path, r, &new_id)
    })();
    env.hold_interrupts(false);
    res
}

/// The refusal of a port that answers neither Katapult's CONNECT, nor
/// Kiseki's Identify, nor Klipper's identify at `kb`: nothing was sent but
/// those probes.
fn neither(name: &str, path: &str, r: Rates, kb: u32, e: &str) -> Failure {
    Failure::refused(

            Message::error(if r.link == r.katapult {
                format!(
                    "{name}: {path} answers neither Katapult's CONNECT nor Kiseki's Identify at {} baud ({e}), nor Klipper's \
                     identify at {kb} baud (--klipper-baud)",
                    r.link
                )
            } else {
                format!(
                    "{name}: {path} answers neither Katapult's CONNECT at {} baud, nor Kiseki's Identify at {} baud ({e}), nor \
                     Klipper's identify at {kb} baud (--klipper-baud)",
                    r.katapult, r.link
                )
            })
            .detail(
                "a UART has no 1200-baud touch: a board that runs other firmware than Klipper cannot be reset into Katapult from here",
            )
            .help(format!(
                "enter Katapult by hand (a double reset, or its button, if its build has them) and run this again: a waiting \
                 Katapult is found on the port; check that the image runs the UART at {} baud (the link's `baud=`) and \
                 Katapult at {} baud ({}); if the link's `baud=` was just changed, the board still runs its old rate: \
                 `ks-device --serial {path} --baud <old rate> bootloader`, then this command with `--port {path} --yes`; \
                 or write it through a debug probe (`ks-fw debug-run --dead-board`)",
                r.link,
                r.katapult,
                r.katapult_source()
            )),
    )
}

/// The bootloader request over the UART link, the wait for Katapult on the
/// same port, the write and the come-back check.
#[allow(clippy::too_many_arguments)]
fn reset_and_write(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    path: &str,
    r: Rates,
    mut s: Box<dyn Session>,
    img: &[u8],
    new_id: &str,
    origin: &Origin,
) -> Result<String, Failure> {
    match s.enter_bootloader() {
        Ok(kiseki_proto::BootloaderKind::Katapult | kiseki_proto::BootloaderKind::Simulated) => {
            env.gap();
            env.line("Entering Katapult");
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
            return Err(Failure::refused_written(
                Message::error(format!(
                    "{name} does not know the bootloader request ({e}): its image is older than the request (2026-12-03)"
                ))
                .detail("a UART has no 1200-baud touch to reset it instead")
                .help("enter Katapult by hand (a double reset, or its button) and run this again, or write it through a debug probe (`ks-fw debug-run --dead-board`)"),
            ));
        }
        Err(EnterError::NoReply(e)) => {
            // The board resets right after its reply, so the reply can be
            // cut; whether it reset is what the wait for Katapult shows.
            env.gap();
            env.notice(&format!(
                "No reply to the bootloader request ({e}); it may be resetting"
            ));
        }
    }
    // The session's port is closed before the raw one opens (an exclusive
    // open each).
    drop(s);
    let c = wait_for_katapult(p, env, name, path, r, false)?;
    write_session(
        p,
        env,
        name,
        c,
        img,
        &format!("{path} at {} baud", r.katapult),
        &recover(path),
        origin,
    )?;
    if p.request.no_image() {
        return come_back_backup(p, env, name, path, r, &origin.ran);
    }
    come_back(p, env, name, path, r, new_id)
}

/// CONNECT on the port until Katapult answers, at most
/// `timeouts.bootloader`.
fn wait_for_katapult(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    path: &str,
    r: Rates,
    klipper: bool,
) -> Result<Client<Box<dyn Port>>, Failure> {
    let port = match env.open_katapult_uart(path, r.katapult) {
        Ok(port) => port,
        Err(e) => {
            let m = Message::error(format!(
                "{name} was asked into Katapult, but {path} cannot be opened again ({e}): nothing was written"
            ));
            return Err(Failure::failed(if klipper {
                // The board left Klipper (decision 9): without Katapult it
                // is in its ROM loader now, where some boards power a
                // heater.
                let mut roms = Vec::new();
                crate::klipper::note_rom_loaders(env, &mut roms);
                crate::klipper::not_in_katapult(m, &roms, true)
                    .detail(format!("or it waits in Katapult on {path}"))
                    .detail(recover(path))
            } else {
                m.detail(format!(
                    "{name} waits in Katapult or runs its old image; its old image is intact"
                ))
                .detail(recover(path))
            }));
        }
    };
    let mut c = Client::new(port, env.clock());
    c.retry = Retry {
        reply_timeout: AFTER_RESET_WAIT,
        attempts: u32::MAX,
        busy_pause: Retry::default().busy_pause,
        stall_bound: p.timeouts.bootloader,
    };
    match c.connect() {
        Ok(_) => {
            env.line(&format!("Katapult on {path}"));
            c.retry = Retry::default();
            Ok(c)
        }
        Err(e @ KError::Layout { assumption, .. }) => Err(in_bootloader(
            Message::error(format!(
                "Katapult on {path} does not answer CONNECT as expected ({e})"
            ))
            .detail(format!(
                "nothing was written, {name}'s old image is intact (power-cycle to start it)"
            ))
            .detail_opt(layout_note(Some(assumption)))
            .detail(recover(path)),
        )),
        Err(e) if klipper => {
            // The board left Klipper: without Katapult it is in its ROM
            // loader now, where some boards power a heater.
            let mut roms = Vec::new();
            crate::klipper::note_rom_loaders(env, &mut roms);
            let m = Message::error(format!(
                "Katapult did not answer on {path} at {} baud within {} s ({e}): nothing was written",
                r.katapult,
                p.timeouts.bootloader.as_secs()
            ));
            let m = crate::klipper::not_in_katapult(m, &roms, true);
            Err(Failure::failed(m.help(format!(
                "install Katapult (docs/user/05-flashing.md \"Installing Katapult\"), or check that it is built for {} baud ({}) \
                 and its application start {:#010x}",
                r.katapult,
                r.katapult_source(),
                p.target.app_start
            ))))
        }
        Err(e) => Err(Failure::failed(
            Message::error(format!(
                "Katapult did not answer on {path} at {} baud within {} s ({e}): nothing was written",
                r.katapult,
                p.timeouts.bootloader.as_secs()
            ))
            .detail(format!(
                "{name} probably runs its old image again (the reset did not reach Katapult), or its Katapult was built for \
                 another rate than {} baud ({})",
                r.katapult,
                r.katapult_source()
            ))
            .help(format!(
                "power-cycle it (nothing was written: the old image starts) and check that its Katapult was built for {} baud; \
                 a Katapult built for another rate is named in the board file: `bootloader \"katapult\" offset=... baud=<rate>`",
                r.katapult
            )),
        )),
    }
}

/// 4.4 on a UART: Identify on the same port until the board answers (it
/// starts 100 ms after COMPLETE), at most `timeouts.come_back`.
fn come_back(
    p: &FlashPlan,
    env: &mut dyn Env,
    name: &str,
    path: &str,
    r: Rates,
    new_id: &str,
) -> Result<String, Failure> {
    let clock = env.clock();
    let end = clock.now() + p.timeouts.come_back;
    let last = loop {
        let e = match env.open_uart(path, r.link).and_then(|mut s| s.identify()) {
            Ok(ident) => return came_back_as(p, env, name, new_id, &ident),
            Err(e) => e,
        };
        if clock.now() >= end {
            break e;
        }
        if env.interrupted() {
            return Err(Failure::failed(
                Message::error(format!(
                    "interrupted while waiting for {name}: the image was written and the board started, but was not checked"
                ))
                .help("check it by starting the daemon"),
            ));
        }
        clock.sleep(p.timeouts.poll);
    };
    Err(Failure::failed(
        Message::error(format!(
            "{name} did not answer Identify on {path} at {} baud within {} s ({last})",
            r.link,
            p.timeouts.come_back.as_secs()
        ))
        .detail("the image was written and read back through Katapult, then started; the board may wait in Katapult again")
        .help(format!(
            "power-cycle it and start the daemon; if it waits in Katapult, run this again (a waiting Katapult is found on {path})"
        )),
    ))
}
