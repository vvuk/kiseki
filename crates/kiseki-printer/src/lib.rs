// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-printer`: one long-running process per printer that owns the
//! machine, accepts commands from several clients at once, runs one print
//! job at a time and publishes state.
//!
//! Slices 1 and 2: a simulated printer ([`sim_source`]) or the config's
//! real devices ([`real_source`]); bring-up retried while no device
//! answers, `session.reconnect` after a lost link. Two layers:
//!
//! * [`core`]: [`Daemon`], [`DaemonHandle`]; command, intake and
//!   publisher threads on a `kiseki_time::Clock`. Tests and in-process
//!   users drive it through [`LocalClient`] without a socket.
//! * [`server`]: the Unix socket and the loopback WebSocket in real time.
//!   Its threads never take part in a virtual world and never touch the
//!   machine: they hand requests to [`DaemonHandle::submit_text`] and
//!   write what their [`Sink`] collected.
//! * [`auth`]: the API tokens of the TCP port (the token file, its
//!   verbs, the server's constant-time check and reload).
//! * [`monitor`]: the monitor's feed (`/monitor/ws`, `/monitor/history`)
//!   fed by the telemetry sampler, its panics contained.
//! * [`firmware`]: the firmware paths (request zip, images upload) run
//!   by the release package's own `ks-fw` as a child process.
//!
//! The wire types are `kiseki-api`'s.

// Output goes through kiseki-term or `write!` to a stream, never `print!`:
// the macros panic on a closed pipe or a hangup (docs/development.md,
// "CLI messages").
#![warn(clippy::print_stdout, clippy::print_stderr)]
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod auth;
mod convert;
pub mod core;
mod eddy;
pub mod files;
pub mod firmware;
pub mod journal;
mod model;
pub mod monitor;
pub mod oneshot;
pub mod replay;
pub mod server;
pub mod setup;
pub mod setup_board;
pub mod setup_firmware;
pub mod setup_flash;
pub mod setup_schema;

pub use crate::convert::SimDiag;
pub use crate::core::{
    CRASH_LIMIT, CRASH_WINDOW, ClientId, ConfigLoader, Daemon, DaemonHandle, DaemonOptions,
    FatalGuard, FatalHook, FlashHookAt, HostIo, HostLimits, HostMessage, LinkSource, Links,
    LocalClient, MAX_HOST_MESSAGE, SIGNAL_CLIENT, SimDiagFn, Sink, SocketIo,
    bring_up_fault_is_benign,
};

use kiseki_machine::sim::{SimOptions, SimPrinter};
use std::sync::{Arc, Mutex};

/// The device locks a [`real_source`] keeps between sessions. A flash
/// job, whose tool is another process and claims the board itself,
/// releases them once the session has ended; the next bring-up takes
/// them again.
#[derive(Clone, Default)]
pub struct DeviceLocks(Arc<Mutex<Vec<kiseki_machine::Ownership>>>);

impl DeviceLocks {
    fn set(&self, new: Vec<kiseki_machine::Ownership>) {
        *self.0.lock().unwrap_or_else(|p| p.into_inner()) = new;
    }

    /// Drop every lock, then wait at most `limit` until this process holds
    /// none of them: the links of the ended session share them, and go
    /// with the last user of its machine. `Err`: the lock files still held.
    pub fn release(
        &self,
        clock: &kiseki_time::Clock,
        limit: std::time::Duration,
    ) -> Result<(), Vec<String>> {
        let old = std::mem::take(&mut *self.0.lock().unwrap_or_else(|p| p.into_inner()));
        let mut left: Vec<std::path::PathBuf> =
            old.iter().map(|o| o.lock_path().to_path_buf()).collect();
        drop(old);
        let t0 = clock.now();
        loop {
            left.retain(|p| kiseki_machine::held_here(p));
            if left.is_empty() {
                return Ok(());
            }
            if clock.elapsed(t0) >= limit {
                return Err(left.iter().map(|p| p.display().to_string()).collect());
            }
            clock.sleep(std::time::Duration::from_millis(20));
        }
    }
}

/// A link source for the config's real devices, and the locks it keeps: every bring-up opens
/// them anew with `kiseki_machine::open_links_with` (serial paths, USB
/// devices by id under `/dev/serial/by-id`, CAN discovery on Linux). Dropping the links closes
/// them; nothing runs at close.
///
/// Device ownership (`kiseki_link::owner`, ksk-67fo): the source keeps
/// the persistent locks of its last successful claim for as long as it
/// lives (the daemon's life): each device's identity (USB id and
/// previous id, CAN device, CAN interface) and the node of a device that
/// has no USB identity (a pty, a non-USB tty), across closed sessions,
/// `no-device` retries, faults, reconnects and reloads. Every opener of a
/// serial node by any path also takes the USB identity of the board
/// behind it, so no other process can take an owned board while the port
/// is closed between attempts, under its old or a new `ttyACM*` name. The
/// node lock of a USB board is held only by the open link (it goes with
/// the port), so another board that later gets that node number is not
/// blocked. Each attempt claims the config's devices before opening any;
/// a refusal (another process owns a device) fails the attempt with that
/// error, keeping the locks already held. A successful claim replaces the
/// held set, so a reload that drops a device releases it. A flash job
/// releases the whole set for as long as its tool runs
/// ([`DeviceLocks::release`]).
///
/// The CAN bring-up waits for the devices' previous host to time out
/// (K-638), and the bring-up of UART devices stays silent on their ports
/// for as long (`kiseki_machine::devices::uart_quiet_period`: a UART has
/// no session signal); the devices run the host-loss timeout the previous
/// session set, so the source remembers the longest one of the last config
/// that came up and bounds the wait by the larger of it and the new
/// config's. After a restart that is unknown: the new config's (and the
/// default) bound it.
pub fn real_source(opts: kiseki_machine::OpenOptions) -> (LinkSource, DeviceLocks) {
    let locks = DeviceLocks::default();
    let held = locks.clone();
    // Per CAN interface: the longest timeout of the last config that came up.
    let mut previous: Vec<(String, std::time::Duration)> = Vec::new();
    let source: LinkSource = Box::new(move |cfg, progress| {
        let claimed = kiseki_machine::claim_devices(cfg).map_err(|e| e.to_string())?;
        // The node locks in `claimed` are held until the links have
        // their own; the old set goes only after the new one is held.
        let mut o = opts.clone();
        o.progress = Some(progress.clone());
        // One bound for all interfaces: the longest remembered.
        o.previous_host_loss = previous.iter().map(|p| p.1).max();
        let opened = kiseki_machine::open_links_with(cfg, &o);
        if opened.is_ok() {
            previous = cfg
                .devices
                .iter()
                .filter_map(|d| match &d.link.transport {
                    kiseki_config::Transport::Can { interface, .. } => Some(interface.clone()),
                    _ => None,
                })
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .filter_map(|i| kiseki_machine::devices::longest_host_loss(cfg, &i).map(|t| (i, t)))
                .collect();
            // The UART devices too: a reload's quiet period covers what
            // they run.
            previous.extend(
                kiseki_machine::devices::longest_uart_host_loss(cfg)
                    .map(|t| ("uart".to_string(), t)),
            );
        }
        held.set(claimed.into_iter().filter(|o| o.persistent()).collect());
        opened
            .map(|(links, notes)| Links {
                links,
                notes,
                on_close: None,
                sim: None,
            })
            .map_err(|e| e.to_string())
    });
    (source, locks)
}

/// `--sim-firmware-mismatch` names that are not devices of `cfg`, as the
/// refusal to give (`None`: every name is a device).
pub fn unknown_sim_devices(cfg: &kiseki_config::PrinterConfig, names: &[String]) -> Option<String> {
    let unknown: Vec<&str> = names
        .iter()
        .filter(|n| !cfg.devices.iter().any(|d| &d.name == *n))
        .map(String::as_str)
        .collect();
    (!unknown.is_empty()).then(|| {
        let devices: Vec<&str> = cfg.devices.iter().map(|d| d.name.as_str()).collect();
        format!(
            "--sim-firmware-mismatch {}: not a device of the config (its devices: {})",
            unknown.join(", "),
            devices.join(", ")
        )
    })
}

/// The simulated printer of a [`sim_source`], while its session is up
/// (tests inject faults through it).
pub type SimSlot = Arc<Mutex<Option<SimPrinter>>>;

/// A link source that spawns a simulated printer for the config
/// (`opts.clock` is the clock the daemon is spawned on) and stops it when
/// the session closes.
pub fn sim_source(opts: SimOptions) -> (LinkSource, SimSlot) {
    sim_source_with(opts, Vec::new())
}

/// [`sim_source`] whose devices named in `firmware_mismatch` report
/// another build hash than the config implies (`--sim-firmware-mismatch`:
/// a simulated board that runs firmware not built for the config, so the
/// bring-up refuses it as it would a real one). The names are looked up in
/// the config of each bring-up; a name that is not one of its devices
/// fails that bring-up ([`unknown_sim_devices`]).
pub fn sim_source_with(opts: SimOptions, firmware_mismatch: Vec<String>) -> (LinkSource, SimSlot) {
    let (source, slot, _) = sim_source_flashable(opts, firmware_mismatch);
    (source, slot)
}

/// The `--sim-firmware-mismatch` devices of a [`sim_source_flashable`]:
/// a name taken out runs the config's build from its next bring-up on (a
/// flash from the Setup page with a stand-in tool, `--sim-flash`).
pub type SimMismatch = Arc<Mutex<Vec<String>>>;

/// [`sim_source_with`], with the mismatching devices shared.
pub fn sim_source_flashable(
    opts: SimOptions,
    firmware_mismatch: Vec<String>,
) -> (LinkSource, SimSlot, SimMismatch) {
    let slot = SimSlot::default();
    let s = slot.clone();
    let shared: SimMismatch = Arc::new(Mutex::new(firmware_mismatch));
    let names = shared.clone();
    let source: LinkSource = Box::new(move |cfg, _| {
        let firmware_mismatch = names.lock().map(|g| g.clone()).unwrap_or_default();
        if let Some(e) = unknown_sim_devices(cfg, &firmware_mismatch) {
            return Err(e);
        }
        let o: SimOptions;
        let opts = if firmware_mismatch.is_empty() {
            &opts
        } else {
            o = SimOptions {
                board_hash: (0..cfg.devices.len())
                    .map(|i| {
                        firmware_mismatch.contains(&cfg.devices[i].name).then(|| {
                            crate::setup_firmware::other_build_hash(cfg.expected_build(i).hash)
                        })
                    })
                    .collect(),
                ..opts.clone()
            };
            &o
        };
        let (sim, links) = SimPrinter::spawn(cfg, opts)?;
        let notes = sim.notes().to_vec();
        if let Ok(mut g) = s.lock() {
            *g = Some(sim);
        }
        let s = s.clone();
        let d = s.clone();
        // Called by the publisher thread outside the machine lock; it takes
        // the slot's mutex (as `on_close` does), so `SimPrinter::toolhead`
        // and `can_bus().frames()` must stay non-blocking reads.
        let sim: crate::SimDiagFn = Arc::new(move || {
            d.lock()
                .ok()
                .and_then(|g| {
                    g.as_ref().map(|sim| SimDiag {
                        toolhead: sim.toolhead(),
                        can_frames: sim.can_bus().map(|b| b.frames()),
                    })
                })
                .unwrap_or_default()
        });
        Ok(Links {
            links,
            notes,
            sim: Some(sim),
            on_close: Some(Box::new(move || {
                let sim = s.lock().ok().and_then(|mut g| g.take());
                if let Some(sim) = sim {
                    sim.stop();
                }
            })),
        })
    });
    (source, slot, shared)
}

/// A failed thread, as `ks-printer`'s panic hook records it: lock-free,
/// so that the hook (which runs on the panicking thread before it unwinds,
/// while it may hold any lock) can neither block nor lose the record.
#[derive(Debug, Default)]
pub struct FailedThread {
    failed: std::sync::atomic::AtomicBool,
    name: std::sync::OnceLock<String>,
}

impl FailedThread {
    /// Record a failure of `thread` (the first name is kept).
    pub fn record(&self, thread: &str) {
        let _ = self.name.set(thread.to_string());
        self.failed.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Whether a failure was recorded, with the first thread's name.
    pub fn get(&self) -> Option<&str> {
        self.failed
            .load(std::sync::atomic::Ordering::SeqCst)
            .then(|| self.name.get().map_or("unnamed", String::as_str))
    }
}

/// The process's panic hook (`ks-printer` installs it; tests install
/// the same): runs on the panicking thread before it unwinds (it may hold
/// any lock). It prints the panic with `default`; then, unless the thread
/// runs contained code ([`kiseki_machine::contain`]: a panic in the monitor
/// feed only turns the feed off, one in a motion stage only the stage), it
/// records the thread in `failed` without
/// taking a lock and calls `on_failure` (the exit timer), nothing else.
pub fn panic_hook(
    default: Box<dyn Fn(&std::panic::PanicHookInfo<'_>) + Send + Sync>,
    failed: Arc<FailedThread>,
    on_failure: impl Fn() + Send + Sync + 'static,
) -> Box<dyn Fn(&std::panic::PanicHookInfo<'_>) + Send + Sync> {
    Box::new(move |info| {
        default(info);
        if kiseki_machine::contain::contained() {
            return;
        }
        failed.record(std::thread::current().name().unwrap_or("unnamed"));
        on_failure();
    })
}
