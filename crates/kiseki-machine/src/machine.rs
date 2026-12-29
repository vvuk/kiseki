// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The machine: devices from a printer config, their supervision, and
//! motion in toolhead space.

use crate::MachineError;
use crate::emergency_stop::{Notice, StopBy, StopNotice};
use crate::kinematics::{Kinematics, KinematicsModel, LinearMap, Unreachable};
use crate::lookahead::{Cornering, MoveSpec};
use crate::planner::{self, Phases, Profile};
use crate::queue::{
    AllowExtrusion, Engine, ExtrusionGuard, Item, MotionStats, PrintAction, Queue, QueueOptions,
    QueueState,
};
use crate::references::{MotorChange, Which};
use kiseki_config::{Axis, DeviceConfig, HostLossTimeout, LinkClass, PrinterConfig, Transport};
use kiseki_host::motion::Mirror;
use kiseki_host::relay::{Hub, HubConfig, HubLink, RouteTiming};
use kiseki_host::trigger::Device;
use kiseki_host::{Client, Event, HostError};
use kiseki_motion_eval::{ONE, RawPosition};
use kiseki_proto::*;
use kiseki_time::{Clock, Joiner, Lock, LockGuard, Monitor};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Requested speed of a force-move, mm/s, before the configured axis and
/// toolhead limits cap it (default, DECIDED 2026-12-02 (user): 5 mm/s,
/// slow enough to watch and stop a blind move; every surface takes a
/// `speed` to override it).
pub const FORCE_MOVE_SPEED: f64 = 5.0;

/// Default speed of [`Machine::force_move_stepper`], mm/s.
pub const STEPPER_MOVE_SPEED: f64 = 2.0;
/// One move of [`Machine::stepper_buzz`], mm.
pub(crate) const BUZZ_MM: f64 = 1.0;
/// How often [`Machine::stepper_buzz`] moves there and back.
pub(crate) const BUZZ_CYCLES: usize = 5;
/// The pause after each time.
pub(crate) const BUZZ_PAUSE: Duration = Duration::from_millis(750);

/// Furthest one [`Machine::force_move_stepper`] moves a motor of an axis
/// with several, mm.
pub const STEPPER_MOVE_MAX: f64 = 5.0;

/// Machine life cycle (see `docs/host-architecture.md`, "Machine").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// No device connected yet.
    Disconnected,
    /// Every device identified and checked against the config; clocks
    /// synchronised. Drivers not configured.
    Connected,
    /// Drivers configured; motors released.
    Configured,
    /// Motors enabled (holding); moves and homing allowed.
    Ready,
    /// A device fault, link loss or failed move: every reachable device
    /// was halted, homing is lost. Needs [`Machine::recover`].
    Faulted(String),
    /// Halted and released by [`Machine::shutdown`]; final.
    Shutdown,
}

impl std::fmt::Display for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            State::Disconnected => f.write_str("disconnected"),
            State::Connected => f.write_str("connected (drivers not configured)"),
            State::Configured => f.write_str("configured (motors released)"),
            State::Ready => f.write_str("ready (motors enabled)"),
            State::Faulted(r) => write!(f, "faulted ({r})"),
            State::Shutdown => f.write_str("shut down"),
        }
    }
}

/// A device link, as opened from the config or provided by a simulator.
pub enum MachineLink {
    /// In-memory link (simulator, real time).
    Mem(kiseki_link::mem::MemLink),
    /// In-memory link in a virtual-time world (simulator).
    Virtual(kiseki_link::vlink::VirtualLink),
    /// Serial port or pty (USB CDC-ACM, UART, `ks-sim --pty`).
    Serial(kiseki_link::serial::SerialLink),
    /// A node on an in-memory CAN bus (simulator, real time).
    MemCan(kiseki_link::canlink::CanLink<kiseki_link::membus::MemBusEnd>),
    /// SocketCAN.
    #[cfg(target_os = "linux")]
    Can(kiseki_link::canlink::CanLink<kiseki_link::socketcan_io::SocketCanIo>),
}

impl std::fmt::Debug for MachineLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            MachineLink::Mem(_) => "MachineLink::Mem",
            MachineLink::Virtual(_) => "MachineLink::Virtual",
            MachineLink::Serial(_) => "MachineLink::Serial",
            MachineLink::MemCan(_) => "MachineLink::MemCan",
            #[cfg(target_os = "linux")]
            MachineLink::Can(_) => "MachineLink::Can",
        })
    }
}

/// CAN ids of node `id`: (host sends, device sends). Node ids are
/// assigned by discovery at every start (`kiseki_link::can_discovery`).
pub fn can_ids(node_id: u8) -> (u32, u32) {
    kiseki_link::can_discovery::node_ids(node_id)
}

/// Open every device's link as the config says. Devices with
/// `Transport::Sim` cannot be opened here (use `sim::SimPrinter`).
pub fn open_links(cfg: &PrinterConfig) -> Result<Vec<MachineLink>, MachineError> {
    open_links_report(cfg).map(|(l, _)| l)
}

/// [`open_links`], also returning notes (CAN devices not in the config,
/// discovery warnings). USB devices given by `id=` are looked up under
/// `/dev/serial/by-id`; CAN devices are discovered on each interface
/// (node ids assigned now) and matched by id.
pub fn open_links_report(
    cfg: &PrinterConfig,
) -> Result<(Vec<MachineLink>, Vec<String>), MachineError> {
    open_links_with(cfg, &OpenOptions::default())
}

/// The device locks a config's devices need ([`kiseki_link::owner`]):
/// a USB device by its id (and its `previous-id`; held even while it is
/// absent) and, when present, by the node its `/dev/serial/by-id` entry
/// resolves to (found by listing the directory, nothing opened); a `path=`
/// device by the node its path resolves to and the USB identity of the
/// board behind that node, if any ([`kiseki_link::owner::usb_ids_of_node`]:
/// sysfs and by-id, nothing opened); a CAN device by
/// (interface, id), and each CAN interface once (discovery is bus-wide).
/// Simulated devices need none.
pub fn device_claims(cfg: &PrinterConfig) -> Result<Vec<kiseki_link::owner::Claim>, MachineError> {
    use kiseki_link::owner::Claim;
    let mut out = Vec::new();
    for d in &cfg.devices {
        match &d.link.transport {
            Transport::Serial { path } => out.push(Claim::Serial(path.clone())),
            Transport::UsbId { id } => {
                out.push(Claim::UsbId(id.clone()));
                if let Some(p) = &d.link.previous_id {
                    out.push(Claim::UsbId(p.clone()));
                }
                // Absent: the identity locks above are what is held.
                if let Ok(p) = crate::devices::find_usb_for(
                    &kiseki_link::owner::identity_roots().by_id,
                    &d.name,
                    id,
                    d.link.previous_id.as_deref(),
                ) {
                    out.push(Claim::Serial(p.to_string_lossy().into_owned()));
                }
            }
            Transport::Can { interface, id, .. } => {
                out.push(Claim::Can(interface.clone()));
                out.push(Claim::CanDevice {
                    interface: interface.clone(),
                    id: id.clone(),
                });
            }
            // The spidev node has no lock: a second user shares the bus.
            Transport::Process | Transport::Sim => {}
        }
    }
    Ok(out)
}

/// Claim every device of `cfg` ([`device_claims`],
/// [`kiseki_link::owner::claim_all`]: sorted, all or nothing, never
/// blocking). The error names the device and its owner.
pub fn claim_devices(
    cfg: &PrinterConfig,
) -> Result<Vec<kiseki_link::owner::Ownership>, MachineError> {
    let claims = device_claims(cfg)?;
    kiseki_link::owner::claim_all(&claims).map_err(|e| {
        let (device, link) = match &e {
            kiseki_link::owner::OwnershipError::InUse { device, .. }
            | kiseki_link::owner::OwnershipError::NotFound { device, .. }
            | kiseki_link::owner::OwnershipError::LockDir { device, .. }
            | kiseki_link::owner::OwnershipError::Changed { device } => {
                (owner_device_name(cfg, device), device.clone())
            }
        };
        MachineError::Open {
            device,
            link,
            msg: e.to_string(),
        }
    })
}

/// The config device(s) behind a claimed link name, for errors.
fn owner_device_name(cfg: &PrinterConfig, link: &str) -> String {
    let names: Vec<&str> = cfg
        .devices
        .iter()
        .filter(|d| match &d.link.transport {
            Transport::Serial { path } => path == link,
            Transport::Can { interface, .. } => link.contains(&format!("`{interface}`")),
            Transport::UsbId { id } => {
                link.contains(id.as_str())
                    || d.link
                        .previous_id
                        .as_deref()
                        .is_some_and(|p| link.contains(p))
            }
            Transport::Process | Transport::Sim => false,
        })
        .map(|d| d.name.as_str())
        .collect();
    if names.is_empty() {
        link.to_string()
    } else {
        names.join("`, `")
    }
}

/// How [`open_links_with`] opens links.
#[derive(Debug, Clone, Default)]
pub struct OpenOptions {
    /// Reset CAN node ids even if another host's traffic is seen on the
    /// bus (`ks-device --force-can-reset`).
    pub force_can_reset: bool,
    /// CAN discovery timing; `None`: from the config
    /// (`devices::discovery_options`).
    pub discovery: Option<kiseki_host::can_discovery::DiscoveryOptions>,
    /// The longest host-loss timeout the devices may be running from the
    /// previous session (the previous config's, on a reload or reconnect);
    /// the wait for their host to time out is at least that long.
    /// `None`: not known (a restart).
    pub previous_host_loss: Option<std::time::Duration>,
    /// Told when the bring-up waits for the devices' previous host
    /// (`None`: silent). Replaces the one in `discovery`.
    pub progress: Option<kiseki_host::can_discovery::Progress>,
    /// The program that is run for a device that is a process of this host
    /// (`mcu "linux"`): one whose `main` calls
    /// [`kiseki_linux::run_from_args`]. `None`: this program has none, and such
    /// a device is refused.
    pub process_program: Option<std::path::PathBuf>,
    /// The real-time priority such a process asks for (the hub's).
    pub process_priority: Option<u8>,
}

/// [`open_links_report`] with options.
pub fn open_links_with(
    cfg: &PrinterConfig,
    opts: &OpenOptions,
) -> Result<(Vec<MachineLink>, Vec<String>), MachineError> {
    if let Some(d) = cfg.devices.iter().find(|d| d.board.info.simulated) {
        return Err(MachineError::Open {
            device: d.name.clone(),
            link: d.link.transport.to_string(),
            msg: format!(
                "board `{}` is marked `simulated #true` (no real hardware): use it only with the simulator (`--sim`)",
                d.board.id
            ),
        });
    }
    // What the config describes but no firmware can be built for (a CAN
    // bridge on a chip without bridge firmware): refused before anything
    // is touched.
    for d in &cfg.devices {
        kiseki_config::firmware_options::refuse_unbuilt(d).map_err(|msg| MachineError::Open {
            device: d.name.clone(),
            link: d.link.transport.to_string(),
            msg,
        })?;
    }
    // Every device's lock before any device is touched (the links take
    // their own handles of the same locks as they open).
    let _claims = claim_devices(cfg)?;
    let mut notes = Vec::new();
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut can: Vec<Option<MachineLink>> = cfg.devices.iter().map(|_| None).collect();
    // A device that bridges a CAN interface comes up before discovery on
    // that interface: its tty is opened first.
    for (i, d) in cfg.devices.iter().enumerate() {
        if d.bridge.is_some() {
            can[i] = Some(open_serial(d, &mut notes)?);
        }
    }
    #[cfg(target_os = "linux")]
    {
        let mut ifaces: Vec<&str> = Vec::new();
        for d in &cfg.devices {
            if let Transport::Can { interface, .. } = &d.link.transport
                && !ifaces.contains(&interface.as_str())
            {
                ifaces.push(interface);
            }
        }
        for iface in ifaces {
            let open_err = |e: String| MachineError::Open {
                device: crate::devices::can_wanted(cfg, iface)
                    .iter()
                    .map(|w| w.1)
                    .collect::<Vec<_>>()
                    .join("`, `"),
                link: format!("CAN {iface}"),
                msg: e,
            };
            // A bridged interface: wait for it, and check that it is the
            // bridging device's (by its USB strings), in sysfs.
            let probe = crate::bridge::SysfsNet {
                sys: kiseki_link::owner::identity_roots().sys,
            };
            crate::bridge::gate_bridged(cfg, iface, &probe, &Clock::real(), |bi| can[bi].take())?;
            let mut io = kiseki_link::socketcan_io::SocketCanIo::open_discovery(iface)
                .map_err(|e| open_err(format!("{e:?}")))?;
            let mut dopts = opts.discovery.clone().unwrap_or_else(|| {
                crate::devices::discovery_options(cfg, iface, opts.previous_host_loss)
            });
            if opts.progress.is_some() {
                dopts.progress.clone_from(&opts.progress);
            }
            let want = crate::devices::can_wanted(cfg, iface);
            let previous = crate::devices::can_previous(cfg, iface);
            let (links, n) = crate::devices::open_can_bus(
                &want,
                &previous,
                iface,
                &mut io,
                &Clock::real(),
                &dopts,
                opts.force_can_reset,
                |node| {
                    let (tx, rx) = can_ids(node);
                    kiseki_link::socketcan_io::SocketCanIo::open_node(iface, rx)
                        .map(|io| kiseki_link::canlink::CanLink::new(io, tx, rx))
                        .map_err(|e| format!("{e:?}"))
                },
            )?;
            notes.extend(n);
            for (i, l) in links {
                can[i] = Some(MachineLink::Can(l));
            }
        }
    }
    let links = cfg
        .devices
        .iter()
        .zip(&mut can)
        .enumerate()
        .map(|(i, (d, slot))| match &d.link.transport {
            Transport::Process => open_process(cfg, i, opts),
            // Opened already (a bridging device), or now.
            Transport::Serial { .. } | Transport::UsbId { .. } => match slot.take() {
                Some(l) => Ok(l),
                None => open_serial(d, &mut notes),
            },
            #[cfg(target_os = "linux")]
            Transport::Can { interface, .. } => slot.take().ok_or_else(|| MachineError::Open {
                device: d.name.clone(),
                link: interface.clone(),
                msg: "not found by discovery".into(),
            }),
            #[cfg(not(target_os = "linux"))]
            Transport::Can { interface, .. } => {
                let _ = slot; // filled by discovery only with SocketCAN
                Err(MachineError::Open {
                    device: d.name.clone(),
                    link: interface.clone(),
                    msg: "CAN devices need SocketCAN, which is Linux only; this host cannot open them".into(),
                })
            }
            Transport::Sim => Err(MachineError::Open {
                device: d.name.clone(),
                link: "sim".into(),
                msg: "`sim=#true` devices need the simulator (`--sim`)".into(),
            }),
        })
        .collect::<Result<Vec<_>, _>>()?;
    // A UART has no session signal: the ports stay silent until a previous
    // host's session ended on each device (`devices::uart_quiet_period`).
    crate::devices::wait_out_uart_hosts(
        cfg,
        opts.previous_host_loss,
        &Clock::real(),
        opts.progress.as_ref(),
    );
    Ok((links, notes))
}

/// How far the rate a UART port reports may be from the config's `baud=`:
/// a note above [`BAUD_NOTE_PPM`], a refusal above [`BAUD_REFUSE_PPM`]
/// (the device's USART is within 1 % of its rate; a 16x receiver
/// tolerates about 3.75 % between both ends).
pub const BAUD_NOTE_PPM: u64 = 10_000;
/// See [`BAUD_NOTE_PPM`].
pub const BAUD_REFUSE_PPM: u64 = 20_000;

/// The port's reported rate `got` against `want`: `Ok(None)` close
/// enough, `Ok(Some(note))` noticeably off, `Err` too far off for the
/// link to work.
pub fn check_port_baud(
    device: &str,
    want: u32,
    got: Option<u32>,
) -> Result<Option<String>, String> {
    let Some(got) = got else {
        return Ok(Some(format!(
            "UART device `{device}`: the port's baud rate cannot be read back; it should be {want}"
        )));
    };
    let ppm = u64::from(want.abs_diff(got)) * 1_000_000 / u64::from(want.max(1));
    let pct = ppm as f64 / 10_000.0;
    if ppm > BAUD_REFUSE_PPM {
        Err(format!(
            "the port runs at {got} baud, not the {want} of `baud=` ({pct:.1} % off): the serial driver cannot make that rate; choose a `baud=` the host's UART can make (and rebuild the image with it)"
        ))
    } else if ppm > BAUD_NOTE_PPM {
        Ok(Some(format!(
            "UART device `{device}`: the port runs at {got} baud, {pct:.1} % off the {want} of `baud=`; the link may see line errors"
        )))
    } else {
        Ok(None)
    }
}

/// Start the process of device `i`, which is this host itself
/// ([`kiseki_linux`]), and link to it.
fn open_process(
    cfg: &PrinterConfig,
    i: usize,
    opts: &OpenOptions,
) -> Result<MachineLink, MachineError> {
    let d = &cfg.devices[i];
    let err = |msg: String| MachineError::Open {
        device: d.name.clone(),
        link: d.link.transport.to_string(),
        msg,
    };
    let program = opts.process_program.as_deref().ok_or_else(|| {
        err("only ks-printer starts a device that is a process of this host".into())
    })?;
    let accel = cfg
        .accelerometers
        .iter()
        .find(|a| a.device == i)
        .map(|a| {
            Ok::<_, MachineError>(kiseki_linux::AccelSpec {
                kind: a.kind,
                spidev: d.board.spidev_node(&a.resource).ok_or_else(|| {
                    err(format!("accelerometer `{}` is on no spidev bus", a.name))
                })?,
            })
        })
        .transpose()?;
    let spec = kiseki_linux::Spec {
        name: d.name.clone(),
        build_hash: cfg.expected_build(i).hash,
        accel,
        rt_priority: opts.process_priority,
    };
    kiseki_linux::start(program, &spec, &Clock::real())
        .map(MachineLink::Serial)
        .map_err(err)
}

/// Open the serial link of a device on a `path=` or `id=` link; a note
/// about a UART port's rate goes to `notes`.
fn open_serial(d: &DeviceConfig, notes: &mut Vec<String>) -> Result<MachineLink, MachineError> {
    match &d.link.transport {
        Transport::Serial { path } => {
            let err = |msg: String| MachineError::Open {
                device: d.name.clone(),
                link: path.clone(),
                msg,
            };
            let l = kiseki_link::serial::SerialLink::open_at(
                path,
                d.uart_baud.unwrap_or(kiseki_link::serial::DEFAULT_BAUD),
            )
            .map_err(|e| err(e.to_string()))?;
            if let Some(want) = d.uart_baud {
                notes.extend(check_port_baud(&d.name, want, l.baud_rate()).map_err(err)?);
            }
            Ok(MachineLink::Serial(l))
        }
        Transport::UsbId { id } => crate::devices::find_usb_for(
            &kiseki_link::owner::identity_roots().by_id,
            &d.name,
            id,
            d.link.previous_id.as_deref(),
        )
        .and_then(|p| {
            kiseki_link::serial::SerialLink::open(&p.to_string_lossy()).map_err(|e| {
                MachineError::Open {
                    device: d.name.clone(),
                    link: format!("USB device `{id}`"),
                    msg: format!("{}: {e}", p.display()),
                }
            })
        })
        .map(MachineLink::Serial),
        t => Err(MachineError::Open {
            device: d.name.clone(),
            link: t.to_string(),
            msg: "not a serial link".into(),
        }),
    }
}

/// Options.
#[derive(Debug, Clone, Copy)]
pub struct MachineOptions {
    /// Time from planning a move to its start on every device (covers
    /// sending the segments to every motor). PROPOSED 100 ms.
    pub lead: Duration,
    /// Clock sample interval of the background clock service (and during
    /// moves). PROPOSED 100 ms: with the 64-sample window that is 6.4 s of
    /// history, and a model is never older than the 1 s the triggered-move
    /// policy asks for. The samples are the session's lifeline
    /// (`kiseki/host/alive`), so the interval used is at most
    /// [`kiseki_host::LIFELINE_MAX_PERIOD`] (250 ms) whatever is set here.
    pub clock_interval: Duration,
    /// Re-sync when a model is older than this or worse than
    /// `max_uncertainty` before a move (normally the service keeps it
    /// fresh; this is the backstop).
    pub max_age: Duration,
    /// See `max_age`. `None` (the default): each device's config value
    /// (`max-clock-uncertainty-us`, default 350 us); `Some` overrides
    /// every device (tests).
    pub max_uncertainty: Option<Duration>,
    /// Hub (link threads) options. Default: normal scheduling; the CLI
    /// sets [`HubConfig::realtime`] for real devices unless the printer
    /// config says `realtime-priority #false` or `--no-rt` is given. Always
    /// off with in-memory (simulated) links.
    pub hub: HubConfig,
    /// Driver settle time after enable (TMC2209: `ENABLE_SETTLE`).
    pub settle: Duration,
    /// Clock samples at connect.
    pub connect_samples: usize,
    /// Longest cruise segment in motion ticks (default the wire's
    /// `MAX_DURATION`); tests lower it to exercise credit streaming.
    pub max_segment_ticks: u32,
    /// Print-time queue (planner, horizon, streaming).
    pub queue: QueueOptions,
    /// Bring up a device whose image reports another build hash than the
    /// config implies, with a warning instead of the refusal (the CLI's
    /// `--allow-firmware-mismatch`, a development escape hatch; never the
    /// daemon). Every other check stays.
    pub allow_firmware_mismatch: bool,
    /// Every [`MotorPosition::reference_epoch`] is above this: a daemon
    /// raises it for each session, so that no epoch comes back. So is every
    /// handle of [`Machine::moves_begin`].
    pub epochs_above: u64,
    /// Seed of the points where homing touches the bed (`random-distance`).
    /// `None`: from the system. Tests and a simulated printer give one.
    pub tap_seed: Option<u64>,
}

impl Default for MachineOptions {
    fn default() -> Self {
        Self {
            lead: Duration::from_millis(100),
            clock_interval: Duration::from_millis(100),
            max_age: Duration::from_secs(1),
            max_uncertainty: None,
            hub: HubConfig::default(),
            settle: kiseki_host::tmc2209::ENABLE_SETTLE,
            connect_samples: 24,
            max_segment_ticks: kiseki_motion_eval::MAX_DURATION,
            queue: QueueOptions::default(),
            allow_firmware_mismatch: false,
            epochs_above: 0,
            tap_seed: None,
        }
    }
}

/// One motor as the machine tracks it.
#[derive(Debug, Clone)]
pub(crate) struct Motor {
    pub stepper: String,
    pub device: usize,
    pub index: u8,
    /// Microsteps per mm of motor travel.
    pub spm: f64,
    /// -1 for `invert-direction`.
    pub sign: f64,
    /// Device position (bit-exact with the device).
    pub raw: RawPosition,
    /// Machine-frame motor travel at device position 0 (set by homing).
    pub offset_mm: f64,
    /// Travel per mm of filament: 1 for the extruder's stepper, else 0.
    pub e: f64,
}

impl Motor {
    /// Machine-frame travel (mm) of the microstep the motor physically
    /// stands on at device position `raw`. Position convention: the host's
    /// continuous position is `c = raw - 1/2` (microstep `n` is the device
    /// range `[n, n+1)`, its middle `n + 1/2` is host position `n`); the
    /// device emits a step when the whole part of `raw` changes, so the
    /// motor stands on `floor(raw) = round(c)`, which is symmetric under
    /// direction inversion (`round(-c) = -round(c)`) once every motor sits
    /// mid-step (`Inner::align`, run at enable). See
    /// `docs/host-architecture.md`, "Position convention".
    pub fn mm_at(&self, raw: RawPosition) -> f64 {
        let n = (raw >> kiseki_motion_eval::FRAC_BITS) as i64;
        self.sign * n as f64 / self.spm + self.offset_mm
    }
    /// Microsteps the motor stands at (the device's whole microsteps).
    pub fn usteps(&self) -> i64 {
        (self.raw >> kiseki_motion_eval::FRAC_BITS) as i64
    }
    /// Machine-frame travel at the whole microstep it stands at.
    pub fn mm(&self) -> f64 {
        self.sign * self.usteps() as f64 / self.spm + self.offset_mm
    }
    /// Device target (microstep `n`, aimed at its middle so wire rounding
    /// cannot land on the neighbour) for machine-frame travel `mm`.
    pub fn target_for(&self, mm: f64) -> (i64, RawPosition) {
        let n = ((mm - self.offset_mm) * self.spm * self.sign).round() as i64;
        (n, i128::from(n) * i128::from(ONE) + i128::from(ONE / 2))
    }
}

/// A motor group in use ([`Machine::motor_groups`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotorGroupStatus {
    /// The kinematics role (`z`).
    pub role: String,
    /// Its device.
    pub device: String,
    /// Member steppers, leader first.
    pub members: Vec<String>,
    /// Joined, as the host last confirmed.
    pub joined: bool,
}

/// How one device took the session's end ([`Machine::shutdown_report`]).
#[derive(Debug)]
pub struct DeviceEnd {
    /// The device's name.
    pub device: String,
    /// Why its link failed, if it did (read after the shutdown's last
    /// send): nothing was sent to it, it acts on its own host-loss rules.
    pub link_failed: Option<String>,
    /// The config's motors on it.
    pub motors: usize,
    /// What it did not confirm, each with why: a heater's zero duty that
    /// could not be sent, a motor release refused or not answered.
    pub unconfirmed: Vec<String>,
    /// The first motor release error (what [`Machine::shutdown`] returns).
    pub release_error: Option<HostError>,
}

impl DeviceEnd {
    /// The device confirmed the end: its link works, every heater's zero
    /// duty went out and every motor's release was answered.
    pub fn confirmed(&self) -> bool {
        self.link_failed.is_none() && self.unconfirmed.is_empty()
    }
}

/// Per-device status.
#[derive(Debug, Clone)]
pub struct DeviceStatus {
    /// Name.
    pub name: String,
    /// Board id.
    pub board: String,
    /// Clock rate error vs nominal, ppm.
    pub ppm: f64,
    /// Clock model uncertainty now.
    pub uncertainty: Duration,
    /// Clock samples in the model.
    pub samples: usize,
    /// Link failure, if any.
    pub link_failed: Option<String>,
    /// The image id the device reported at bring-up (K-475;
    /// `kiseki_proto::ImageId::NONE` when it sent none). Shown only:
    /// bring-up compares it with nothing (user decision 2026-12-15; the
    /// daemon has no image to compare with).
    pub image_id: kiseki_proto::ImageId,
    /// The build hash the device reported at bring-up (board, link and
    /// firmware options of its image): equal to the config's unless the
    /// machine was started with `allow_firmware_mismatch`.
    pub build_hash: u64,
    /// Link counters of the host side (the relay hub): messages written
    /// to the link (client and priority), bytes of the client messages
    /// (datagram bytes before link framing), datagrams and bytes read.
    pub link: kiseki_host::relay::LinkWriteStats,
}

/// Machine status.
#[derive(Debug, Clone)]
pub struct Status {
    /// State.
    pub state: State,
    /// Homed axes (X, Y, Z).
    pub homed: [bool; 3],
    /// Toolhead position per axis, logical (the bed mesh in force
    /// removed), live (follows the streams mid-move); `None` for an axis
    /// that is not homed.
    pub position: [Option<f64>; 3],
    /// Devices.
    pub devices: Vec<DeviceStatus>,
    /// Every motor's `motor-offset` stage, by stepper name, in machine
    /// order (one without a stage has only [`crate::OffsetStatus::available`]
    /// and what is counted since the machine started).
    pub offsets: Vec<(String, crate::OffsetStatus)>,
    /// Background clock samples taken since connect.
    pub clock_samples: u64,
    /// Faulted: time left until every driver is released
    /// (`faulted-release-timeout`); `None` when not pending (not Faulted,
    /// timeout off, or already released).
    pub release_in: Option<Duration>,
    /// Faulted and the timeout fired: every reachable device confirmed
    /// that all its drivers are released.
    pub fault_released: bool,
    /// Faulted: since when (on the machine's clock).
    pub faulted_since: Option<Instant>,
    /// When the faulted release started (the deadline).
    pub release_started_at: Option<Instant>,
    /// When the last device confirmed its release.
    pub fault_released_at: Option<Instant>,
    /// Devices whose release is started but not confirmed yet (retried
    /// every second; an unreachable device stays here).
    pub unreleased: Vec<String>,
    /// The idle timeout (`machine { idle-timeout }`); `None` = off.
    pub idle_timeout: Option<Duration>,
    /// Time left until the idle timeout releases the machine; `None`
    /// when it is not counting (off, busy, or it already fired in this
    /// idle stretch).
    pub idle_release_in: Option<Duration>,
    /// When the idle timeout last released the machine (this session;
    /// set once the motors' release is confirmed).
    pub idle_released_at: Option<Instant>,
    /// What that release could not switch off (heaters whose zero duty
    /// was not sent); empty when everything went off.
    pub idle_release_errors: Vec<String>,
    /// Heaters.
    pub heaters: Vec<crate::HeaterStatus>,
    /// Temperature sensors without a heater (`temperature-sensor`).
    pub sensors: Vec<crate::SensorStatus>,
    /// Single-colour LEDs (`led`).
    pub leds: Vec<crate::LedStatus>,
    /// Addressable LED chains (`neopixel`).
    pub neopixels: Vec<crate::NeopixelStatus>,
    /// The bed mesh held and whether it is in force ([`Machine::bed_mesh`]).
    pub mesh: Option<(crate::BedMesh, bool)>,
    /// The last result of [`Machine::probe`], while Z's reference is the one
    /// it was measured in. `None` after one that failed.
    pub last_probe: Option<crate::PointProbe>,
    /// Motors (as [`Machine::position`]: predicted from the streams while a
    /// run streams, else where they stand).
    pub motors: Vec<MotorPosition>,
    /// The toolhead in the motor frame (the bed mesh in force not
    /// removed), from the same motor positions; `None` for an axis that is
    /// not homed.
    pub motor_position: [Option<f64>; 3],
    /// With a bed mesh in force, [`Machine::mesh_readout`].
    pub mesh_readout: Option<crate::MeshReadout>,
    /// The toolhead limits in force ([`Machine::toolhead_limits`]), read
    /// in the same look.
    pub limits: ToolheadLimits,
    /// The input shapers in force ([`Machine::shapers`]), read in the
    /// same look.
    pub shapers: Shapers,
}

/// Faulted release of one device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DevRelease {
    /// Not started.
    Idle,
    /// To be sent at the instant.
    Pending(Instant),
    /// Requests sent (seqs still unanswered), retry after the instant.
    Sent(Vec<u8>, Instant),
    /// Every driver of the device confirmed released.
    Done,
}

/// How often the filament fed is read (heater reports come every 250 ms).
const FILAMENT_EVERY: Duration = Duration::from_millis(100);

/// Longest piece of a move that feeds filament (the commit-time
/// cold-extrusion guard checks at least this often). PROPOSED 1 s.
pub(crate) const EXTRUDE_PIECE: Duration = Duration::from_secs(1);

/// Time a device gets to confirm its release before it is retried.
const RELEASE_RETRY: Duration = Duration::from_secs(1);

/// How often the service pass asks each device for its link counters
/// (`kiseki/link/stats`; the receive gap is the longest of this window).
pub const LINK_STATS_INTERVAL: Duration = Duration::from_secs(10);

/// The keepalive-lost message of device `name`: a short first line, then
/// one indented line per fact about what its `group/stopped` said of the
/// arming and its link counters (`stats`: `None` when they could not be
/// read), times from ticks at `rate` ticks per second.
pub(crate) fn keepalive_lost_text(
    name: &str,
    s: &GroupStopped,
    stats: Option<&LinkStats>,
    rate: f64,
) -> String {
    let ms = |t: i32| f64::from(t) * 1e3 / rate.max(1.0);
    let since = |a: Tick, b: Tick| a.wrapping_sub(b) as i32;
    let mut m = format!(
        "device `{name}`: keepalive lost on group {} seq {}\n  alives taken this arming: {}",
        s.group.group, s.group.seq, s.alives
    );
    if s.alives > 0 {
        m += &format!(
            "\n  last alive: {:.1} ms before the stop, deadline {:.1} ms after it",
            ms(since(s.tick, s.last_alive)),
            ms(since(s.deadline, s.last_alive))
        );
    }
    m += &link_stats_text(stats, rate);
    m
}

/// A device's `kiseki/link/stats` as the indented lines of a message;
/// `rate`: its ticks per second.
pub(crate) fn link_stats_text(stats: Option<&LinkStats>, rate: f64) -> String {
    let Some(c) = stats else {
        return "\n  device link counters: not read".into();
    };
    format!(
        "\n  device line errors: overrun {}, framing {}, noise {}, parity {}\n  device receive overruns: {}\n  device frames: dropped {}, refused {}, alives for no arming {}\n  device receive task longest stall: {:.1} ms since the previous counter read",
        c.line_overrun,
        c.line_framing,
        c.line_noise,
        c.line_parity,
        c.rx_overruns,
        c.frames_dropped,
        c.rx_bad,
        c.alive_unmatched,
        f64::from(c.rx_gap_max) * 1e3 / rate.max(1.0)
    )
}

/// The host relay's lines of a keepalive-lost message: `t` as the
/// target's reader captured it when it read the `group/stopped`, link
/// names from `name`.
pub(crate) fn relay_timing_text(t: &RouteTiming, name: impl Fn(usize) -> String) -> String {
    let ms = |d: Duration| d.as_secs_f64() * 1e3;
    let ago = |i: Option<Instant>| match i {
        Some(i) => format!("{:.1} ms", ms(t.at.saturating_duration_since(i))),
        None => "never".into(),
    };
    let mut m = format!(
        "\n  relay in from `{src}`: {} alives, longest gap {:.1} ms, last {} before the report\n  relay reader of `{src}`: longest gap {:.1} ms",
        t.alives_in,
        ms(t.alive_in_gap_max),
        ago(t.last_alive_in),
        ms(t.source_rx_gap_max),
        src = name(t.source),
    );
    for x in &t.targets {
        let n = name(x.link);
        m += &format!(
            "\n  relay out to `{n}`: {} alives, longest gap {:.1} ms, last {} before the report\n  relay out to `{n}`: longest read-to-written {:.1} ms, longest priority write {:.1} ms\n  relay reader of `{n}`: longest gap {:.1} ms",
            x.alives_written,
            ms(x.write_gap_max),
            ago(x.last_write),
            ms(x.latency_max),
            ms(x.prio_write_max),
            ms(x.rx_gap_max)
        );
    }
    m
}

/// A motor's position.
#[derive(Debug, Clone, PartialEq)]
pub struct MotorPosition {
    /// Stepper name.
    pub stepper: String,
    /// Device name.
    pub device: String,
    /// Device motor index.
    pub index: u8,
    /// Whole microsteps.
    /// (While the machine is faulted: where the host had it before, not
    /// where the device stopped it; a recover reads it again.)
    pub usteps: i64,
    /// Machine-frame travel, mm.
    pub mm: f64,
    /// A number that is another one after every loss of the motor's
    /// position reference: enable, release, homing (also of a homed axis),
    /// an axis unhomed, a fault, the recover from it, a driver setup. It
    /// says nothing else; one that was there before never comes back
    /// ([`MachineOptions::epochs_above`]).
    pub reference_epoch: u64,
}

/// Where the machine is.
#[derive(Debug, Clone, PartialEq)]
pub struct Position {
    /// Toolhead X, Y, Z (mm), from the motors' whole microsteps; `None`
    /// for an axis that is not homed.
    pub toolhead: [Option<f64>; 3],
    /// Homed axes.
    pub homed: [bool; 3],
    /// Motors.
    pub motors: Vec<MotorPosition>,
}

/// Configure the input `e` of an endstop, or of an emergency stop button to
/// be watched (`stop`: its pressed level), with its effective pull and verify
/// the device reports it configured (bring-up).
pub(crate) fn configure_input(
    dev: &mut Device<HubLink>,
    dname: &str,
    e: &kiseki_config::EndstopConfig,
    stop: Option<bool>,
) -> Result<(), MachineError> {
    let pull = Some(match e.pull {
        kiseki_config::Pull::None => kiseki_proto::InputPull::None,
        kiseki_config::Pull::Up => kiseki_proto::InputPull::Up,
        kiseki_config::Pull::Down => kiseki_proto::InputPull::Down,
    });
    let dev_err = |source| MachineError::Device {
        device: dname.to_string(),
        source,
    };
    let got = dev
        .client
        .input_config(&kiseki_proto::InputConfig {
            input: e.index,
            pull,
            stop,
        })
        .map_err(dev_err)?;
    let levels = dev.client.read_inputs().map_err(dev_err)?;
    let bit = 1u32.checked_shl(u32::from(e.index)).unwrap_or(0);
    if got != pull || levels.configured & bit == 0 || (levels.watched & bit != 0) != stop.is_some()
    {
        return Err(MachineError::MissingResource {
            device: dname.to_string(),
            what: format!(
                "{} (input {}): the device did not take pull {} (reports {got:?}, configured mask {:#x})",
                e.name,
                e.index,
                e.pull.as_str(),
                levels.configured
            ),
        });
    }
    Ok(())
}

/// One endstop as read now ([`Machine::endstops`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndstopStatus {
    /// Axis it homes.
    pub axis: Axis,
    /// Device name.
    pub device: String,
    /// Board input name.
    pub input: String,
    /// Effective MCU pull (config `pull=`, else the board default).
    pub pull: kiseki_config::Pull,
    /// `pull` comes from the printer config (not the board default).
    pub pull_from_config: bool,
    /// Pull resistor fitted on the board.
    pub external_pull: kiseki_config::Pull,
    /// No pull anywhere: the reading of an open contact is meaningless.
    /// Never set for a stall endstop (the driver drives the line).
    pub floating: bool,
    /// The line reads high.
    pub level_high: bool,
    /// That level means triggered (`trigger=` of the config).
    pub triggered: bool,
}

/// Result of one move.
#[derive(Debug, Clone)]
pub struct MoveReport {
    /// Toolhead distance, mm.
    pub distance: f64,
    /// Planned duration, s.
    pub duration: f64,
    /// The common host start instant.
    pub start_at: Instant,
    /// Per motor: (machine motor index, device, device start tick,
    /// segments, motion ticks).
    pub motors: Vec<(usize, usize, Tick, usize, u64)>,
    /// Max wire-rounding bound over the motors, microsteps.
    pub rounding_bound: f64,
    /// Per involved device: its clock model's uncertainty at the start
    /// instant (the start tick's error bound for symmetric link delay).
    pub start_uncertainty: Vec<(usize, Duration)>,
}

pub(crate) struct Inner {
    pub cfg: Arc<PrinterConfig>,
    /// Toolhead limits in force for moves planned from now on
    /// ([`Machine::set_toolhead_limits`]); never above the config's.
    pub toolhead: ToolheadLimits,
    pub kin: Kinematics,
    /// `kin`'s linear map ([`KinematicsModel::linear`]), taken once at
    /// bring-up ([`exact_map`], which refuses a kinematics without one):
    /// what the exact-segment path builds `MotorMap`s from
    ///. Never changes.
    pub lin: LinearMap,
    pub opts: MachineOptions,
    // Devices before the hub: their clients hold hub links.
    pub devs: Vec<Device<HubLink>>,
    pub hub: Hub,
    pub motors: Vec<Motor>,
    /// Z tilt corrections accumulated per motor (machine motor index, mm)
    /// since the motors were last released (`crate::ztilt`, max-skew);
    /// `None`: unknown (a correction or its undo stopped part way): every
    /// Z tilt run is refused until the motors are released.
    pub zt_skew: Option<Vec<f64>>,
    /// Motor groups in use, the step limit in force per device, the
    /// followers of joined groups (`crate::motor_groups`).
    pub groups: crate::motor_groups::Groups,
    /// The eddy travel guard's last stop (`crate::guard`); cleared when a
    /// probing procedure starts ([`Inner::bed_probe`]).
    pub guard_stop: Option<crate::GuardStop>,
    /// The travel guard has lifted Z blind (Z not homed: before eddy Z
    /// homing's move to its `xy-position`, or after a stop of that move)
    /// since Z was last homed: it does not lift blind again until Z homes
    /// (`crate::guard`, "at most one blind lift"), so repeated homing
    /// attempts cannot walk an unhomed Z into its top.
    pub guard_blind_lift: bool,
    /// Per axis, where the back-off of a homing that found its switch
    /// triggered was to end ([`Inner::homing_coord_here`]). While the axis
    /// is unhomed and the switch has not read open since, later homings
    /// back off to there and no further, so a switch that always reads
    /// triggered cannot walk the axis into its far end. Cleared by a homing
    /// that reads the switch open and where the axis gets a reference
    /// ([`Inner::reference_lost`]).
    pub back_off_end: [Option<(f64, bool)>; 3],
    /// Where the first hop since Z last got a reference found it
    /// ([`Inner::homing_coord_here`]): later ones lift it to
    /// their height above this and no further, so failed homings cannot
    /// walk it into its top. Not shared with `guard_blind_lift`: each is
    /// bounded by itself. Cleared where Z gets a reference
    /// ([`Inner::reference_lost`]).
    pub default_hop_from: Option<(f64, bool)>,
    /// Per axis, where it stood before its hop, or lower if a later hop
    /// started lower: the bound of an approach counts from there
    /// ([`Inner::hopped_away`]). Cleared where the axis gets a reference.
    pub hop_from: [Option<(f64, bool)>; 3],
    /// What the last Z homing left when it was a tap (`crate::tap`): the bed
    /// point where Z's reference is, instead of the config's spot, and the
    /// correction of the eddy probe's readings. Read it through
    /// [`Inner::tapped_at`] and [`Inner::eddy_correction`].
    pub tapped: Option<crate::eddy_correction::Tapped>,
    /// The tap of the last homing of Z, if that was by tap; unlike `tapped`
    /// kept when the motors are released.
    pub tap_homed: Option<crate::TapPoint>,
    /// The last descent of the tap that runs or ran last.
    pub tap_descent: Option<crate::tap::DescentSeen>,
    /// A tap has begun to go down from this Z and is not known to be back up
    /// there: the nozzle may be on the bed. Taken where the command ends
    /// ([`Inner::take_left_down`]).
    pub tap_left_down: Option<f64>,
    /// The bed point the last homing of Z through a load cell touched. Read
    /// it through [`Inner::z_reference_point`].
    pub load_cell_homed_at: Option<(f64, f64)>,
    /// State of the generator that draws the point where a homing touches
    /// the bed (`random-distance`).
    pub tap_rng: u64,
    /// See [`Machine::sim_value_cost`].
    #[cfg(feature = "sim")]
    pub(crate) sim_value_cost: Duration,
    pub state: State,
    pub homed: [bool; 3],
    /// A sensorless homing could not restore a driver's run settings (run
    /// current, chopper; `crate::stall`): its registers are not the
    /// config's. [`Machine::recover`] then goes to Connected, so the drivers
    /// are configured again ([`Machine::configure`] clears it)
    /// before any motor is energised.
    pub drivers_stale: bool,
    /// Per config stepper: a `CHOPCONF.TOFF` set by `SET_TMC_FIELD`
    /// ([`Machine::set_tmc_field`]) in place of the driver's own, `None`:
    /// none. Every later write of the driver's settings (a sensorless
    /// homing's switch and restore) carries it; [`Machine::configure`]
    /// writes the config's values and clears it.
    pub toff: Vec<Option<u8>>,
    /// Per config stepper: the last [`Machine::configure`] wrote StallGuard
    /// with stall detection on (TCOOLTHRS not 0) to its driver. Sensorless
    /// homing and `STALLGUARD_TUNE` are refused, before any driver is
    /// switched and before anything moves, for a stall stepper whose flag
    /// is clear (`crate::stall`): the check reads what bring-up wrote, not
    /// the kinematics again, so the two cannot disagree.
    pub stall_detect: Vec<bool>,
    pub seq: u8,
    pub last_sample: Vec<Instant>,
    pub clock_samples: u64,
    /// Set by [`Machine::abort`]: operations in progress stop (motion: the
    /// fault path; a heat wait: heaters off, no fault).
    pub abort: Arc<AtomicBool>,
    /// Halts requested and not yet run ([`Machine::halt`]): see [`HaltGate`].
    pub(crate) halt_gate: Arc<HaltGate>,
    pub(crate) stop_notice: Arc<Notice>,
    /// Measured host time per segment request, for the start lead.
    pub req_cost: Duration,
    /// Per device: last liveness message sent while Faulted.
    pub last_alive: Vec<Instant>,
    /// Per device: the newest `kiseki/link/stats` read, when it was asked
    /// for ([`LINK_STATS_INTERVAL`]; the telemetry tap shows it).
    pub link_stats: Vec<Option<(Instant, LinkStats)>>,
    /// When each device was last asked (`None`: due at once).
    pub link_stats_at: Vec<Option<Instant>>,
    /// The telemetry tap runs: poll the link counters. The tap is bound in
    /// every `ks-printer serve` with a TCP port, so there each device gets
    /// one small read every 10 s; `run`, `exec` and `--no-telemetry` read
    /// the counters only at a keepalive fault.
    pub link_stats_wanted: bool,
    /// When the machine entered Faulted (cleared when it leaves it).
    pub faulted_at: Option<Instant>,
    /// The faulted-release timeout fired for this fault (release started).
    pub release_started_at: Option<Instant>,
    /// Per device: its faulted release.
    pub release: Vec<DevRelease>,
    /// When the last device confirmed.
    pub fault_released_at: Option<Instant>,
    /// Commands and jobs in progress, activity (the idle timeout).
    pub(crate) activity: Arc<crate::idle::Activity>,
    /// The idle timeout's clock.
    pub(crate) idle: crate::idle::IdleTimer,
    /// Heaters and fans.
    pub peripherals: crate::peripherals::Peripherals,
    /// The print-time queue's motion-thread state.
    pub engine: Engine,
    /// The queue shared with the command thread.
    pub queue: Queue,
    /// When the moves queued with a handle run.
    pub moves: crate::move_log::SharedMoveLog,
    /// Where the motors were; set when the machine starts.
    pub(crate) history: Option<crate::history::SharedHistory>,
    /// Per motor, per class (from rest, cornered, smooth;
    /// `seg_budget::SegClass`) and over all moves: segments per committed move after merging
    /// (EWMA), the predicted cost of a move in the segment budget and the
    /// link limit.
    pub(crate) seg_density: Vec<[f64; crate::seg_budget::N_CLASSES + 1]>,
    /// The queue-time segment budget in queue order (`seg_budget`): reset
    /// wherever `last_dir` is and when motion starts with the queue idle.
    pub(crate) seg_budget: crate::seg_budget::SegBudget,
    /// Direction of the last move queued by `queue_move` (the corner check
    /// of the segment class in `link_limit`); cleared by homing. Not
    /// cleared when a run ends at rest (the budget's junction bound makes
    /// the next move a move from rest anyway).
    pub last_dir: Option<[f64; 4]>,
    /// Input shaping and pressure advance in force (config, then the
    /// run-time setters; changed only with the queue idle). Its pressure
    /// advance is the active toolhead's (`toolheads`).
    pub shaping: crate::shaping::Shaping,
    /// The active toolhead and each toolhead's extruder state
    /// (`crate::toolhead`).
    pub(crate) toolheads: crate::toolhead::Toolheads,
    /// What the active extruder feeds ([`Inner::note_filament`]), and when
    /// to look again.
    filament: crate::toolhead::Filament,
    filament_due: Instant,
    /// Periodic host tasks (`Machine::add_periodic`).
    pub periodic: Vec<crate::queue::Periodic>,
    /// Cold-extrusion guard override (`None`: thermal, see `may_extrude`).
    pub guard: Option<Arc<dyn ExtrusionGuard>>,
    /// The eddy-current probe, if configured.
    pub eddy_probe: Option<crate::eddy_probe::EddyProbeRt>,
    /// The load cells, configured at bring-up and every recover.
    pub(crate) load_cells: Vec<crate::load_cell::LoadCellRt>,
    /// Load-cell readings held for the telemetry tap.
    pub(crate) lc_tele: crate::load_cell::LcTele,
    /// Warnings raised after bring-up (a load cell's configuration failed
    /// at a recover), taken by [`Machine::take_warnings`].
    pub(crate) late_warnings: Vec<String>,
    /// The device and segment of a run that ended on a lost segment, for
    /// [`Inner::note_segment_lost`].
    pub(crate) segment_lost: Option<(usize, String)>,
    /// The bed mesh in force (`crate::mesh`): applied while X, Y and Z are
    /// homed; discarded when Z is homed again.
    pub mesh: Option<crate::mesh::BedMesh>,
    /// The last [`Machine::probe`]: `None` from its start until it has
    /// succeeded, and dropped by [`Inner::reference_lost`] with Z's
    /// reference.
    pub last_probe: Option<crate::PointProbe>,
    /// A resonance measurement is running (`Machine::resonance_measure`,
    /// from its pre-flight to its end): every motion command is refused
    /// ([`Inner::require_ready`]).
    pub measuring: bool,
    /// An accelerometer recording is running (`Machine::accel_record`,
    /// from its start of the stream to its stop): every motion command is
    /// refused ([`Inner::require_ready`]); a recording runs at rest.
    pub recording: bool,
    /// A live accelerometer stream runs ([`crate::accel_live`]): the thread
    /// that opened it may queue moves, everything else that needs the
    /// machine is refused ([`Inner::require_ready`]).
    pub streaming: Option<std::thread::ThreadId>,
    /// TEST HOOK: the last resonance recording's sample indices and their
    /// print times, with the run's epoch ([`Machine::last_measure_timing`]).
    pub last_timing: Option<(Instant, Vec<(u64, f64)>)>,
    /// Per motor: its `motor-offset` stage (`crate::offset`).
    pub offsets: Vec<crate::offset::OffsetSlot>,
    /// The motors' position references (`crate::references`).
    pub(crate) refs: crate::references::References,
    /// What happened to the stages, until taken.
    pub(crate) offset_events: std::collections::VecDeque<crate::OffsetEvent>,
}

/// What `Inner::link_limit` found for one move: its speed limit and what
/// it costs the segment budget.
#[derive(Debug, Clone)]
pub(crate) struct SegPlan {
    /// Velocity limit along the path, mm/s (infinite: none).
    pub v_limit: f64,
    /// Per motor class of the predicted segment count.
    pub classes: crate::seg_budget::SegClasses,
    /// Per motor predicted segments (0 for motors the move does not turn).
    pub costs: Vec<f64>,
    /// Upper bound of the move's entry speed, mm/s.
    pub v_entry: f64,
    /// Least duration the segment budget demands, s (0: none).
    pub demanded: f64,
}

/// A device problem found while servicing: which device (if known) and why.
#[derive(Debug, Clone)]
pub(crate) struct Lost {
    pub device: Option<usize>,
    pub reason: String,
}

impl From<Lost> for MachineError {
    fn from(l: Lost) -> Self {
        MachineError::Faulted(l.reason)
    }
}

/// Inputs `kiseki/input/levels` can report (width of its `levels` bitmask).
pub(crate) const INPUT_LEVEL_BITS: u8 = 32;

/// Toolhead limits (`SET_VELOCITY_LIMIT`): the config's kinematics
/// `max-velocity`, `max-accel` and `square-corner-velocity`, or lower
/// values set at run time. Per-axis, per-motor and extruder limits apply
/// on top. A move is planned with the values in force when it is queued
/// and keeps them (`docs/host-architecture.md`, "Toolhead limits at run
/// time").
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToolheadLimits {
    /// Largest toolhead speed, mm/s.
    pub velocity: f64,
    /// Largest toolhead acceleration, mm/s^2.
    pub accel: f64,
    /// Square-corner velocity, mm/s.
    pub square_corner_velocity: f64,
}

/// The input shapers of X and Y ([`Machine::shapers`],
/// [`Machine::restore_shaping`]); `None`: no shaper on that axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shapers {
    /// Axis X.
    pub x: Option<kiseki_config::ShaperConfig>,
    /// Axis Y.
    pub y: Option<kiseki_config::ShaperConfig>,
}

impl ToolheadLimits {
    /// The config's values (the ceiling).
    pub fn of_config(cfg: &PrinterConfig) -> Self {
        let k = &cfg.kinematics;
        Self {
            velocity: k.max_velocity,
            accel: k.max_accel,
            square_corner_velocity: k.square_corner_velocity,
        }
    }

    /// The cornering parameters for moves planned under these limits:
    /// `base` (the config's) with the deviation of this square-corner
    /// velocity at this accel, and each axis' velocity step never above
    /// `base`'s. A junction's speed `sqrt(A R)` with `A` at most this
    /// accel is then at every angle at most what the config's values
    /// allow to moves at the full toolhead accel (`v² <= v_sc² k(θ)` with
    /// `v_sc` at most the config's).
    pub fn cornering(&self, cfg: &PrinterConfig, base: Cornering) -> Cornering {
        if *self == Self::of_config(cfg) {
            return base;
        }
        let mut c = base;
        let k = Cornering::from_square_corner(self.square_corner_velocity, self.accel, base.e_jump);
        c.deviation = k.deviation;
        let own = self.axis_jump(cfg);
        for (jump, own) in c.axis_jump.iter_mut().zip(own) {
            *jump = jump.min(own);
        }
        c
    }

    /// [`Cornering::axis_jump`] under these limits: `sqrt(8 a_i δ)`, for
    /// an axis the config gives less acceleration than the toolhead. For
    /// any other the vector cornering limit is at least as strict.
    fn axis_jump(&self, cfg: &PrinterConfig) -> [f64; 3] {
        let k = Cornering::from_square_corner(self.square_corner_velocity, self.accel, 0.0);
        Axis::ALL.map(|ax| {
            let ai = cfg.axis(ax).max_accel;
            if self.accel > 0.0 && ai > 0.0 && ai < cfg.kinematics.max_accel {
                (8.0 * ai * k.deviation).sqrt()
            } else {
                f64::INFINITY
            }
        })
    }
}

/// A printer: its devices and motion.
pub struct Machine {
    pub(crate) inner: Arc<Lock<Inner>>,
    /// The config as started: what never changes in it.
    cfg: Arc<PrinterConfig>,
    /// The config in force: `cfg` with the heater controls and input
    /// shapers saved since ([`Machine::config`]).
    config: std::sync::Mutex<Arc<PrinterConfig>>,
    stop: Arc<AtomicBool>,
    abort: Arc<AtomicBool>,
    halt_gate: Arc<HaltGate>,
    activity: Arc<crate::idle::Activity>,
    service: Option<Joiner<()>>,
    motion: Option<Joiner<()>>,
    pub(crate) queue: Queue,
    pub(crate) moves: crate::move_log::SharedMoveLog,
    pub(crate) history: crate::history::SharedHistory,
    qopts: QueueOptions,
    cornering: Cornering,
    clock: Clock,
    cleared_faults: Vec<ClearedFault>,
    warnings: Vec<String>,
    recover_gate: std::sync::Mutex<Option<RecoverGate>>,
    stop_notice: Arc<Notice>,
}

/// A halt requested and not yet run (the halt-pending marker), kept apart
/// from the per-operation abort flag so that nothing that starts or clears
/// an operation can erase it.
///
/// The rule (docs/host-architecture.md "Halt and exit paths"):
/// [`Machine::halt`] raises `pending` (and records its reason) BEFORE it
/// sets the abort flag and waits for the machine lock, which it takes with
/// [`Lock::lock_urgent`] (no other caller takes the lock first); it lowers
/// `pending` only after the fault has been applied under the lock. While
/// `pending` is raised:
/// - [`Inner::begin_op`] refuses to start an operation (it faults the
///   machine with the halt's reason at once, before anything moves);
/// - every place that clears the abort flag ([`Inner::clear_abort`]) sets
///   it again, so the flag stays raised and every abort check inside an
///   operation (motion supervision, homing and mesh stages, probing, the
///   enable settle, recover) still ends the operation.
///
/// It also carries the abort hold ([`Machine::hold_abort`]): while held,
/// nothing clears the abort flag, so an abort meant for the command a
/// front end has taken is not dropped by its operation's start (K-142).
#[derive(Debug, Default)]
pub(crate) struct HaltGate {
    pending: std::sync::atomic::AtomicUsize,
    reason: std::sync::Mutex<Option<String>>,
    abort_held: AtomicBool,
}

impl HaltGate {
    fn reason_slot(&self) -> std::sync::MutexGuard<'_, Option<String>> {
        self.reason
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Count and reason change together under the reason lock, so a
    /// raised count always has a reason (two halts racing a lower cannot
    /// leave a pending halt reported as the generic text).
    fn raise(&self, reason: &str) {
        let mut r = self.reason_slot();
        r.get_or_insert_with(|| reason.to_string());
        self.pending.fetch_add(1, Ordering::SeqCst);
    }

    fn lower(&self) {
        let mut r = self.reason_slot();
        if self.pending.fetch_sub(1, Ordering::SeqCst) == 1 {
            *r = None;
        }
    }

    /// The reason of a halt requested and not yet run.
    pub(crate) fn pending(&self) -> Option<String> {
        let r = self.reason_slot();
        if self.pending.load(Ordering::SeqCst) == 0 {
            return None;
        }
        Some(r.clone().unwrap_or_else(|| "emergency halt".into()))
    }
}

/// See [`Machine::hold_abort`]. Dropping it ends the hold and clears the
/// abort flag (unless a halt is pending).
#[must_use = "the hold ends when it is dropped"]
pub struct AbortHold {
    abort: Arc<AtomicBool>,
    gate: Arc<HaltGate>,
}

impl Drop for AbortHold {
    fn drop(&mut self) {
        self.gate.abort_held.store(false, Ordering::SeqCst);
        clear_abort(&self.abort, &self.gate);
    }
}

/// See [`Machine::hold_halt_pending`].
#[doc(hidden)]
pub struct HaltPendingHold(Arc<HaltGate>);

impl Drop for HaltPendingHold {
    fn drop(&mut self) {
        self.0.lower();
    }
}

/// Asked by [`Machine::recover`] under the machine lock before it clears a
/// fault ([`Machine::set_recover_gate`]). Must not block.
pub type RecoverGate = Arc<dyn Fn() -> bool + Send + Sync>;

/// A fault a device still held from an earlier session, cleared by
/// [`Machine::connect`].
#[derive(Debug, Clone, PartialEq)]
pub struct ClearedFault {
    /// Device name.
    pub device: String,
    /// The fault as the device latched it, or as it reported it.
    pub fault: kiseki_proto::Fault,
    /// `true`: the device's latched fault (cleared); `false`: a further
    /// fault record the device reported at bring-up.
    pub latched: bool,
}

impl std::fmt::Display for ClearedFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let x = &self.fault;
        if self.latched {
            write!(
                f,
                "device `{}` held fault {:?} ({:?}, {:?}, detail {}) from a previous session; cleared",
                self.device, x.code, x.source, x.severity, x.detail
            )
        } else {
            write!(
                f,
                "device `{}` reported fault {:?} ({:?}, {:?}, detail {}) at bring-up",
                self.device, x.code, x.source, x.severity, x.detail
            )
        }
    }
}

impl std::fmt::Debug for Machine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Machine")
            .field("config", &self.cfg.file)
            .finish()
    }
}

#[track_caller]
pub(crate) fn lock(m: &Lock<Inner>) -> LockGuard<'_, Inner> {
    m.lock()
}

/// See [`Inner::clear_abort`]. Never clears while an abort hold is taken
/// ([`Machine::hold_abort`]).
fn clear_abort(abort: &AtomicBool, gate: &HaltGate) {
    if gate.abort_held.load(Ordering::SeqCst) {
        return;
    }
    abort.store(false, Ordering::SeqCst);
    if gate.pending.load(Ordering::SeqCst) > 0 {
        abort.store(true, Ordering::SeqCst);
    }
}

impl Machine {
    /// The machine's time source: virtual for a simulated printer in a
    /// virtual world, real otherwise. Front ends (G-code `G4`, CLI
    /// `sleep`) wait on it.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// Connect every device (`links[i]` is device `i` of the config) and
    /// check it against the config: identify (schema hash, protocol
    /// version), board hash, link kind, motor and input counts, driver
    /// kind and address; then synchronise clocks and start the background
    /// clock service. Ends in [`State::Connected`].
    pub fn connect(
        cfg: PrinterConfig,
        links: Vec<MachineLink>,
        opts: MachineOptions,
    ) -> Result<Machine, MachineError> {
        Self::connect_with(cfg, links, opts, &mut |_| {})
    }

    /// [`Machine::connect`], calling `on_fault` for each fault a device
    /// held or reported ([`Machine::cleared_faults`]) right after it is
    /// cleared on that device, before anything else of the bring-up runs
    /// (a caller that keeps a record of it, as the daemon's latch file,
    /// writes it while the window in which only the device knew of the
    /// fault is shortest).
    ///
    /// A bring-up that fails after it has started a device (anything sent
    /// beyond identify) makes every device it started safe before it
    /// returns: halted, heaters off, every motor released, best effort,
    /// 200 ms per request, a device that does not answer skipped
    /// ([`MachineError::BringUpCleanup`] carries the original error and
    /// what failed). The config's host-loss timeout is set on the devices
    /// only once every device has passed, so a failed bring-up never
    /// leaves a device with another timeout than it had (ksk-qung).
    pub fn connect_with(
        cfg: PrinterConfig,
        links: Vec<MachineLink>,
        opts: MachineOptions,
        on_fault: &mut dyn FnMut(&ClearedFault),
    ) -> Result<Machine, MachineError> {
        Self::connect_inner(cfg, links, opts, on_fault, true)
    }

    /// [`Machine::connect_with`]; `timeouts`: set the config's host-loss
    /// timeouts at the end (false: the caller does, after more steps of
    /// its bring-up, [`Machine::start_with`]).
    fn connect_inner(
        cfg: PrinterConfig,
        links: Vec<MachineLink>,
        opts: MachineOptions,
        on_fault: &mut dyn FnMut(&ClearedFault),
        timeouts: bool,
    ) -> Result<Machine, MachineError> {
        if links.len() != cfg.devices.len() {
            return Err(MachineError::Refused(format!(
                "{} links for {} devices",
                links.len(),
                cfg.devices.len()
            )));
        }
        let kin = Kinematics::from_config(&cfg).map_err(MachineError::Refused)?;
        // The exact-segment path needs a linear map. Config validation
        // already refuses a kinematics without one (`kinematics::exact_map`
        // at load); this is the backstop for a machine built another way,
        // before any device is identified, configured or energised.
        let lin = exact_map(&kin)?.clone();
        let toolheads = crate::toolhead::Toolheads::of_config(&cfg);
        // Never real-time priority for a simulated world (in-memory links).
        let simulated = links
            .iter()
            .any(|l| matches!(l, MachineLink::Mem(_) | MachineLink::Virtual(_)));
        let mut hub_cfg = opts.hub;
        if simulated {
            hub_cfg.rt_priority = None;
        }
        let mut hub = Hub::with_config(hub_cfg);
        let hub_links: Vec<HubLink> = links
            .into_iter()
            .map(|l| match l {
                MachineLink::Mem(m) => hub.attach(m),
                MachineLink::Virtual(v) => hub.attach(v),
                MachineLink::Serial(s) => hub.attach(s),
                MachineLink::MemCan(c) => hub.attach(c),
                #[cfg(target_os = "linux")]
                MachineLink::Can(c) => hub.attach(c),
            })
            .collect::<Result<_, _>>()
            .map_err(|e| MachineError::Refused(e.to_string()))?;
        let mut cleared_faults = Vec::new();
        let mut warnings: Vec<String> = Vec::new();
        let desc_of = |d: &DeviceConfig| match &d.link.transport {
            Transport::Serial { path } => path.clone(),
            Transport::UsbId { id } => format!("USB device `{id}`"),
            Transport::Can { interface, id, .. } => format!("CAN {interface} device `{id}`"),
            Transport::Process => "its process on this host".into(),
            Transport::Sim => "the simulator".into(),
        };
        let map_err = |d: &DeviceConfig, e: HostError| {
            match e {
                HostError::Timeout(_) | HostError::Link(_) => MachineError::NoAnswer {
                    device: d.name.clone(),
                    // A UART at the wrong rate is silence too: nothing tells
                    // the host what rate the image runs.
                    link: match d.uart_baud {
                        Some(b) => format!(
                            "{} at {b} baud (the image must be built with `baud={b}` (`uart-baud`); reflash after changing `baud=`)",
                            desc_of(d)
                        ),
                        None => desc_of(d),
                    },
                    source: e,
                },
                e => MachineError::Device {
                    device: d.name.clone(),
                    source: e,
                },
            }
        };
        // Pass 1, for EVERY device before anything is cleared, armed or
        // enabled on any of them: identify, then the id, the build hash
        // and the link kind. A device refused here (and so every device
        // before it) has been sent nothing but the identify request; all
        // sessions end with the refusal. A device found under its previous
        // id (on a `path=` link the id is only known from this reply) is
        // refused after the identify request and nothing more.
        let mut identified = Vec::new();
        for (idx, (d, link)) in cfg.devices.iter().zip(hub_links).enumerate() {
            let desc = desc_of(d);
            // A session from the start (ksk-ah7s): identify and describe
            // never count whatever the client is; every clock exchange
            // after them is the session's lifeline (`kiseki/host/alive`).
            let mut c = Client::new(link);
            c.set_session(true);
            let (client, info) = Device::identified(c).map_err(|e| map_err(d, e))?;
            if let Some(want) = &d.link.device_id
                && let Some(got) = client.identity()
                && got.device_id.as_str() != want
            {
                if d.link.previous_id.as_deref() == Some(got.device_id.as_str()) {
                    return Err(MachineError::PreviousId {
                        device: d.name.clone(),
                        link: desc.clone(),
                        expected: want.clone(),
                        got: got.device_id.to_string(),
                    });
                }
                return Err(MachineError::IdMismatch {
                    device: d.name.clone(),
                    link: desc.clone(),
                    expected: want.clone(),
                    got: got.device_id.to_string(),
                });
            }
            // The build hash: board, the exact link and the firmware
            // options the config derives (the function `cargo fw`
            // uses).
            let build = cfg.expected_build(idx);
            if info.board_hash != build.hash {
                let board_file = d.board_file.display().to_string();
                let why = crate::devices::board_mismatch_why(
                    &build,
                    info.board_hash,
                    &d.board.id,
                    &board_file,
                    &d.link.name,
                    &crate::devices::known_boards(&cfg),
                );
                if !opts.allow_firmware_mismatch {
                    return Err(MachineError::BoardMismatch {
                        device: d.name.clone(),
                        board: d.board.id.clone(),
                        file: board_file,
                        expected: build.hash,
                        got: info.board_hash,
                        why,
                    });
                }
                // With an rtd in the config or in the image the channels are
                // not the board's thermistors in order: only the matching
                // image is sure to have the config's.
                let rtd = cfg.channels.get(idx).is_some_and(|c| !c.rtds().is_empty())
                    || client.identity().is_some_and(|i| {
                        let v = i.firmware.as_str();
                        v.ends_with(kiseki_board::rtd::VERSION_SUFFIX)
                    });
                warnings.push(crate::devices::firmware_mismatch_warning(
                    &d.name,
                    info.board_hash,
                    build.hash,
                    &why,
                    rtd,
                ));
            }
            let want = match d.link.kind {
                LinkClass::Usb => LinkKind::Usb,
                LinkClass::Can => LinkKind::Can,
                LinkClass::Uart => LinkKind::Uart,
                LinkClass::Process => LinkKind::Virtual,
            };
            if info.link != want {
                return Err(MachineError::LinkMismatch {
                    device: d.name.clone(),
                    link: d.link.name.clone(),
                    expected: want,
                    got: info.link,
                });
            }
            identified.push((client, info));
        }
        // Pass 2 and the checks after it: every device started (sent
        // anything beyond identify) is in `started`, made safe if any
        // step fails (or panics) before the machine exists.
        let mut started = Started {
            devs: Vec::new(),
            names: cfg.devices.iter().map(|d| d.name.clone()).collect(),
        };
        let rest = (|| -> Result<_, MachineError> {
            let devs = &mut started.devs;
            // Per device: its motor-group state after the bring-up split.
            let mut group_states = Vec::new();
            // Pass 2: per device, the clock exchange, then what changes the
            // device's state.
            for (d, (client, info)) in cfg.devices.iter().zip(identified) {
                let clock =
                    kiseki_host::clock::ClockModel::new(info.caps.tick_rate_hz, client.clock())
                        .on_can(d.can_bitrate);
                devs.push(Device {
                    client,
                    info,
                    clock,
                    max_uncertainty: Some(
                        opts.max_uncertainty
                            .unwrap_or(Duration::from_micros(u64::from(
                                d.max_clock_uncertainty_us,
                            ))),
                    ),
                });
                let Some(dev) = devs.last_mut() else {
                    continue;
                };
                dev.sync_clock(opts.connect_samples, Duration::from_millis(2))
                    .map_err(|e| map_err(d, e))?;
                // A fault latched before this session (e.g. `HostLost` after the
                // previous host went away) would refuse every enable: report
                // it and clear it.
                let ack = dev
                    .client
                    .clear_fault_ack()
                    .map_err(|e| MachineError::Device {
                        device: d.name.clone(),
                        source: e,
                    })?;
                let mut cleared = ack.cleared;
                // A locked-out device answers `None` and sends the fault it
                // holds again, last (after any raised earlier at boot): name
                // that one, as the device does.
                let mut drained = dev.client.drain_events();
                let held = drained.iter().rev().find_map(|e| match e {
                    Event::Fault(f) => lock_out_cause(f).map(|why| (*f, why)),
                    _ => None,
                });
                if let Some((fault, why)) = held {
                    return Err(MachineError::LockedOut {
                        device: d.name.clone(),
                        fault,
                        why,
                    });
                }
                if ack.watched != 0 {
                    let again = crate::emergency_stop::unwatch(dev, &d.name, ack.watched)?;
                    drained.extend(dev.client.drain_events());
                    // The same press again adds nothing; after a harmless
                    // `HostLost` or none it is the fault to report.
                    if cleared.is_none_or(|f| f.code == kiseki_proto::FaultCode::HostLost) {
                        cleared = again.or(cleared);
                    }
                }
                let before = cleared_faults.len();
                if let Some(f) = cleared {
                    cleared_faults.push(ClearedFault {
                        device: d.name.clone(),
                        fault: f,
                        latched: true,
                    });
                }
                // Faults the device reported besides its latch (it keeps only
                // its first `StopMotion` or worse; later ones are records,
                // published as they are raised): those that reached this
                // session (raised after the identify drain, or still queued
                // on the device), so that a serious one behind a `HostLost`
                // latch is not lost. Records published before this host
                // connected are gone.
                for e in &drained {
                    if let Event::Fault(f) = e
                        && cleared != Some(*f)
                    {
                        cleared_faults.push(ClearedFault {
                            device: d.name.clone(),
                            fault: *f,
                            latched: false,
                        });
                    }
                }
                for c in &cleared_faults[before..] {
                    on_fault(c);
                }
                // The host-loss timeout is set at the end, once every device
                // has passed: a failed bring-up leaves each device's as it was.
            }
            // Split every motor group before the positions are read (a
            // restarted host adopts no grouping, whatever mask the device
            // holds); a latched fault refuses it, so this pass follows
            // every device's clear. `enable` joins.
            for (dev, d) in devs.iter_mut().zip(&cfg.devices) {
                let st =
                    crate::motor_groups::split_all(dev).map_err(|why| MachineError::Device {
                        device: d.name.clone(),
                        source: HostError::Invalid(why),
                    })?;
                group_states.push(st);
            }
            let used = cfg
                .axes
                .iter()
                .filter_map(|a| Some((a.endstop.as_ref()?, a.endstop_floating())));
            let buttons = cfg
                .emergency_stops
                .iter()
                .map(|b| (&b.input, b.input.floating()));
            for (e, floating) in used.chain(buttons) {
                let ecaps = devs[e.device].info.caps;
                if e.index >= INPUT_LEVEL_BITS {
                    return Err(MachineError::MissingResource {
                        device: cfg.devices[e.device].name.clone(),
                        what: format!(
                            "{} is input {}: endstops and buttons must be inputs 0..{} (`kiseki/input/levels` reports {} inputs)",
                            e.name,
                            e.index,
                            INPUT_LEVEL_BITS - 1,
                            INPUT_LEVEL_BITS
                        ),
                    });
                }
                if e.index >= ecaps.inputs {
                    return Err(MachineError::MissingResource {
                        device: cfg.devices[e.device].name.clone(),
                        what: format!(
                            "{} is input {}, the device has {} inputs",
                            e.name, e.index, ecaps.inputs
                        ),
                    });
                }
                configure_input(&mut devs[e.device], &cfg.devices[e.device].name, e, None)?;
                if floating {
                    warnings.push(format!(
                    "input {}:{} has no pull anywhere (no resistor on the board, `pull=\"none\"`): an open switch or open-collector probe floats; homing refuses while it reads triggered",
                    cfg.devices[e.device].name, e.name
                ));
                }
            }
            let mut motors = Vec::new();
            for s in &cfg.steppers {
                let caps = devs[s.motor.device].info.caps;
                let dname = &cfg.devices[s.motor.device].name;
                if s.motor.index >= caps.motors {
                    return Err(MachineError::MissingResource {
                        device: dname.clone(),
                        what: format!(
                            "stepper `{}` uses motor {} ({}), the device has {} motors{}",
                            s.name,
                            s.motor.index,
                            s.motor.name,
                            caps.motors,
                            if caps.motors == 0 {
                                " (an image without motors? the firmware build log lists them)"
                            } else {
                                ""
                            }
                        ),
                    });
                }
                if s.motor.index < 8 && caps.unavailable_motors & (1 << s.motor.index) != 0 {
                    // A soldered SPI driver is also left unused by an image
                    // built without the driver SPI bus.
                    let soldered_spi = s.driver.as_ref().is_some_and(|d| {
                        d.kind == kiseki_config::ModuleKind::Tmc5160 && d.socket.is_none()
                    });
                    let spi = if soldered_spi {
                        ", or the image was built without its driver SPI bus (no `spi-bus` declared for the device when it was built: `spi-bus` unset)"
                    } else {
                        ""
                    };
                    return Err(MachineError::MissingResource {
                        device: dname.clone(),
                        what: format!(
                            "stepper `{}` uses socket {} (motor {}), which this firmware image leaves unused (`unused-motors` of the device's `firmware` node, naming {}{spi}): remove it there and run `cargo fw build --config <printer config> --device <name>`, or move the stepper to another socket",
                            s.name, s.motor.name, s.motor.index, s.motor.name
                        ),
                    });
                }
                if caps.queue_depth < 4 || caps.groups < 1 {
                    return Err(MachineError::MissingResource {
                        device: dname.clone(),
                        what: format!(
                            "queue depth {} and {} stop groups; need at least 4 and 1",
                            caps.queue_depth, caps.groups
                        ),
                    });
                }
                // Every driver alike: the image's build-time driver table
                // (board file + the config's socket modules) says what is
                // there; a motor with an entry is gated from boot until
                // configured below.
                let info = devs[s.motor.device]
                    .client
                    .driver_info(s.motor.index)
                    .map_err(|e| MachineError::Device {
                        device: dname.clone(),
                        source: e,
                    })?;
                match (&s.driver, info) {
                    (Some(want), Some(got)) => {
                        if got.kind != wire_kind(want.kind) || got.address != want.address {
                            return Err(MachineError::DriverMismatch {
                                stepper: s.name.clone(),
                                msg: format!(
                                    "device reports {:?} at address {}, the {} says {} at {} (an image built for another config? rebuild it: `cargo fw build --config <printer config> --device {dname}`)",
                                    got.kind,
                                    got.address,
                                    if s.module.is_some() {
                                        "config's socket module"
                                    } else {
                                        "board file"
                                    },
                                    want.kind.chip(),
                                    want.address
                                ),
                            });
                        }
                    }
                    (None, None) => {
                        warnings.push(format!(
                        "stepper `{}` ({}:{}): no driver register bus (socket module or plain STEP/DIR driver): its current is whatever the module is set to (VREF), nothing is configured over UART",
                        s.name, dname, s.motor.name
                    ));
                    }
                    (Some(want), None) => {
                        return Err(MachineError::DriverMismatch {
                            stepper: s.name.clone(),
                            msg: format!(
                                "the device's image has no {} for motor {} (its driver table is built from the printer config): rebuild the image: `cargo fw build --config <printer config> --device {dname}`",
                                want.kind.chip(),
                                s.motor.index
                            ),
                        });
                    }
                    (None, Some(got)) => {
                        return Err(MachineError::DriverMismatch {
                            stepper: s.name.clone(),
                            msg: format!(
                                "the device's image has a {:?} for motor {} that the config does not configure (its driver table is built from the printer config): rebuild the image: `cargo fw build --config <printer config> --device {dname}`",
                                got.kind, s.motor.index
                            ),
                        });
                    }
                }
                let p = devs[s.motor.device]
                    .client
                    .request::<kiseki_proto::Position>(&GetPosition {
                        motor: s.motor.index,
                    })
                    .map_err(|e| MachineError::Device {
                        device: dname.clone(),
                        source: e,
                    })?
                    .map_err(|e| MachineError::Device {
                        device: dname.clone(),
                        source: HostError::Invalid(format!("{e:?}")),
                    })?;
                motors.push(Motor {
                    stepper: s.name.clone(),
                    device: s.motor.device,
                    index: s.motor.index,
                    spm: s.steps_per_mm(),
                    sign: if s.invert { -1.0 } else { 1.0 },
                    raw: p.position,
                    offset_mm: 0.0,
                    // E is the active toolhead's axis: its extruder's
                    // steppers, no other.
                    e: if s
                        .drives
                        .toolhead()
                        .is_some_and(|t| Some(t) == toolheads.active())
                    {
                        1.0
                    } else {
                        0.0
                    },
                });
            }
            let used = crate::motor_groups::resolve(&cfg, &group_states, &mut warnings);
            // The step-rate check uses the all-joined limit on a device with
            // a group in use: that is what `Ready` runs at.
            let joined_limits: Vec<u8> = group_states
                .iter()
                .enumerate()
                .map(|(d, st)| {
                    if used.iter().any(|g| g.device == d) {
                        st.limit_joined
                    } else {
                        st.limit
                    }
                })
                .collect();
            check_step_rates(&cfg, &kin, devs, &motors, &joined_limits)?;
            let groups = crate::motor_groups::Groups {
                used,
                limit: group_states.iter().map(|s| s.limit).collect(),
                limit_joined: group_states.iter().map(|s| s.limit_joined).collect(),
                follow: vec![None; motors.len()],
            };
            let peripherals = crate::peripherals::Peripherals::connect(&cfg, devs)?;
            let eddy_probe = crate::eddy_probe::EddyProbeRt::connect(&cfg, devs, &mut warnings);
            let load_cells = crate::load_cell::connect(&cfg, devs, &mut warnings);
            if timeouts {
                for (dev, d) in devs.iter_mut().zip(&cfg.devices) {
                    apply_host_timeout(dev, d)?;
                }
                for (i, dev) in devs.iter_mut().enumerate() {
                    crate::emergency_stop::watch_buttons(dev, &cfg, i)?;
                }
            }
            Ok((motors, peripherals, eddy_probe, load_cells, groups))
        })();
        let (motors, mut peripherals, eddy_probe, load_cells, groups) = match rest {
            Ok(r) => r,
            Err(e) => {
                let errs = started.make_safe();
                return Err(e.with_cleanup(errs));
            }
        };
        let devs = std::mem::take(&mut started.devs);
        let abort = Arc::new(AtomicBool::new(false));
        let halt_gate = Arc::new(HaltGate::default());
        let stop_notice = Arc::new(Notice::default());
        let activity = Arc::new(crate::idle::Activity::default());
        let n = devs.len();
        let n_motors = motors.len();
        let cfg = Arc::new(cfg);
        let clock = hub.clock();
        let queue: Queue = Arc::new(Monitor::new(&clock, QueueState::new()));
        let moves = crate::move_log::MoveLog::new(opts.epochs_above);
        let health = Arc::new(crate::health::Health::new(&clock));
        // Watched from now on: a service thread that fails to start
        // leaves the heaters unpowered (fail-safe).
        health.service_started.store(true, Ordering::Relaxed);
        health.service_beat();
        peripherals.health = Some(health.clone());
        peripherals.clock = Some(clock.clone());
        let cornering = {
            let k = &cfg.kinematics;
            let mut c = Cornering::from_square_corner(
                k.square_corner_velocity,
                k.max_accel,
                toolheads
                    .active_of(&cfg)
                    .and_then(|t| t.extruder.as_ref())
                    .map_or(1.0, |x| x.e_jump),
            );
            c.stop_at_corners = opts.queue.stop_at_corners;
            c.axis_jump = ToolheadLimits::of_config(&cfg).axis_jump(&cfg);
            c
        };
        let inner = Arc::new(Lock::new(
            &clock,
            Inner {
                cfg: cfg.clone(),
                kin,
                lin,
                opts,
                devs,
                hub,
                zt_skew: Some(vec![0.0; motors.len()]),
                groups,
                guard_stop: None,
                guard_blind_lift: false,
                back_off_end: [None; 3],
                default_hop_from: None,
                hop_from: [None; 3],
                tapped: None,
                tap_homed: None,
                tap_descent: None,
                tap_left_down: None,
                load_cell_homed_at: None,
                tap_rng: opts.tap_seed.unwrap_or_else(crate::tap::system_seed),
                #[cfg(feature = "sim")]
                sim_value_cost: Duration::ZERO,
                mesh: None,
                last_probe: None,
                measuring: false,
                recording: false,
                streaming: None,
                last_timing: None,
                toolhead: ToolheadLimits::of_config(&cfg),
                motors,
                state: State::Connected,
                homed: [false; 3],
                drivers_stale: false,
                toff: vec![None; cfg.steppers.len()],
                stall_detect: vec![false; cfg.steppers.len()],
                seq: 0,
                last_sample: vec![clock.now(); n],
                clock_samples: 0,
                abort: abort.clone(),
                halt_gate: halt_gate.clone(),
                stop_notice: stop_notice.clone(),
                req_cost: Duration::from_millis(2),
                last_alive: vec![clock.now(); n],
                link_stats: vec![None; n],
                link_stats_at: vec![None; n],
                link_stats_wanted: false,
                faulted_at: None,
                release_started_at: None,
                release: vec![DevRelease::Idle; n],
                fault_released_at: None,
                activity: activity.clone(),
                idle: crate::idle::IdleTimer::default(),
                peripherals,
                engine: Engine::default(),
                queue: queue.clone(),
                moves: moves.clone(),
                history: None,
                periodic: Vec::new(),
                seg_density: vec![crate::queue::model::DENSITY_PRIORS; n_motors],
                seg_budget: Default::default(),
                offsets: vec![Default::default(); n_motors],
                refs: crate::references::References::new(n_motors, opts.epochs_above),
                offset_events: Default::default(),
                last_dir: None,
                shaping: crate::shaping::Shaping::new(&cfg, toolheads.active_of(&cfg)),
                toolheads,
                filament: Default::default(),
                filament_due: clock.now(),
                // The thermal guard applies on the simulator as on
                // hardware (a loaded config's extruder always has its
                // toolhead's heater).
                guard: None,
                eddy_probe,
                load_cells,
                lc_tele: crate::load_cell::LcTele::default(),
                late_warnings: Vec::new(),
                segment_lost: None,
            },
        ));
        // A driver may already be energised (a host restart inside the
        // device's host-loss timeout): the motor fans follow the device.
        let history = {
            let mut g = lock(&inner);
            g.seed_motor_state();
            let h = g.new_history();
            g.history = Some(h.clone());
            h
        };
        let (e_jump, sh) = {
            let g = lock(&inner);
            (g.advance_junction(), g.shaping)
        };
        {
            let mut s = queue.lock();
            s.e_jump = e_jump;
            s.advance = (sh.advance, sh.smooth_time);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let service = {
            let (inner, stop, h) = (inner.clone(), stop.clone(), health.clone());
            clock
                .spawn_daemon("machine-service", move || service_loop(&inner, &stop, &h))
                .ok()
        };
        let motion = {
            let (inner, q, h) = (inner.clone(), queue.clone(), health.clone());
            let wake_clock = clock.clone();
            // The relay threads' real-time request, never in a virtual world
            // (`hub_cfg` is already off for simulated links).
            let rt = hub_cfg.rt_priority.filter(|_| !clock.is_virtual());
            clock
                .spawn("machine-motion", move || {
                    crate::queue::engine_loop(&inner, &q, rt, &h, &wake_clock)
                })
                .ok()
        };
        Ok(Machine {
            inner,
            config: std::sync::Mutex::new(cfg.clone()),
            cfg,
            stop,
            abort,
            halt_gate,
            activity,
            service,
            motion,
            queue,
            moves,
            history,
            qopts: opts.queue,
            cornering,
            clock: clock.clone(),
            cleared_faults,
            warnings,
            recover_gate: std::sync::Mutex::new(None),
            stop_notice,
        })
    }

    /// Install a gate on [`Machine::recover`] (every caller: API, G-code
    /// `M999`, a job file): while it answers `false` a faulted machine
    /// stays faulted and `recover` fails with
    /// [`MachineError::RecoverRefused`]. It is asked with the machine lock
    /// held, so a [`Machine::halt`] is either seen by it or runs after the
    /// recover and faults the machine again: an owner that latches its
    /// emergency stop there (the daemon) cannot have a stop undone by a
    /// recover that was already on its way.
    pub fn set_recover_gate(&self, gate: Option<RecoverGate>) {
        *self
            .recover_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = gate;
    }

    /// Install what an emergency stop from inside the machine tells
    /// ([`Machine::emergency_stop`] before it halts, a button's press as the
    /// machine faults on it, possibly under the machine lock): an owner
    /// that latches its emergency stop (the daemon) latches this one too. A
    /// press from before is told at once.
    pub fn set_stop_notice(&self, notice: Option<StopNotice>) {
        self.stop_notice.set(notice);
    }

    /// [`Machine::connect`] then [`Machine::configure`], then the host-loss
    /// timeouts; see [`Machine::start_with`].
    pub fn start(
        cfg: PrinterConfig,
        links: Vec<MachineLink>,
        opts: MachineOptions,
    ) -> Result<Machine, MachineError> {
        Self::start_with(cfg, links, opts, &mut |_| {})
    }

    /// [`Machine::start`] with [`Machine::connect_with`]'s `on_fault`.
    ///
    /// The config's host-loss timeouts are set last, after the drivers are
    /// configured; a failure of the configuration (or of setting them)
    /// shuts the machine down (every device halted, heaters off, every
    /// motor released, as [`Machine::connect_with`] does for its own
    /// steps), so a failed bring-up leaves no device with drivers enabled
    /// or another host-loss timeout than it had (ksk-qung).
    pub fn start_with(
        cfg: PrinterConfig,
        links: Vec<MachineLink>,
        opts: MachineOptions,
        on_fault: &mut dyn FnMut(&ClearedFault),
    ) -> Result<Machine, MachineError> {
        let m = Self::connect_inner(cfg, links, opts, on_fault, false)?;
        // A panic in between: the machine's `Drop` halts and releases.
        let r = m.configure().and_then(|()| m.apply_host_timeouts());
        match r {
            Ok(()) => Ok(m),
            Err(e) => {
                let errs = m.abandon();
                Err(e.with_cleanup(errs))
            }
        }
    }

    /// Set every device's host-loss timeout from the config, and have it
    /// watch its emergency stop buttons.
    fn apply_host_timeouts(&self) -> Result<(), MachineError> {
        let mut g = lock(&self.inner);
        let cfg = g.cfg.clone();
        for (dev, d) in g.devs.iter_mut().zip(&cfg.devices) {
            apply_host_timeout(dev, d)?;
        }
        // Last: a button held now faults the machine as a press does, and
        // no step of the bring-up meets the latched device.
        for (i, dev) in g.devs.iter_mut().enumerate() {
            crate::emergency_stop::watch_buttons(dev, &cfg, i)?;
        }
        Ok(())
    }

    /// A failed bring-up: heaters off, every device halted, every motor
    /// released (as `Drop` does, bounded at 200 ms per request), the
    /// machine shut down; what failed, in words.
    fn abandon(&self) -> Vec<String> {
        let mut g = lock(&self.inner);
        if g.state == State::Shutdown {
            return Vec::new();
        }
        for d in g.devs.iter_mut() {
            d.client.timeout = Duration::from_millis(200);
        }
        g.heaters_off();
        g.halt_all(None);
        let r = g.release_all();
        g.motor_fans_idle();
        g.state = State::Shutdown;
        g.homed = [false; 3];
        self.stop.store(true, Ordering::Relaxed);
        r.err()
            .map(|(d, e)| format!("device `{d}`: release: {e}"))
            .into_iter()
            .collect()
    }

    /// Faults the devices held from an earlier session, cleared at
    /// connect (report them to the user).
    pub fn cleared_faults(&self) -> &[ClearedFault] {
        &self.cleared_faults
    }

    /// Bring-up warnings (e.g. an endstop input with no pull anywhere).
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// The config in force: as started, with the heater controls and input
    /// shapers calibrated and saved since.
    pub fn config(&self) -> Arc<PrinterConfig> {
        self.config
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Change the config in force, both copies, under the machine lock.
    pub(crate) fn change_config(&self, g: &mut Inner, change: impl FnOnce(&mut PrinterConfig)) {
        let mut c = self
            .config
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        change(Arc::make_mut(&mut c));
        g.cfg = c.clone();
    }

    /// Configure every driver from the config (TMC2209 setup, verified,
    /// then "configured" on the device). Motors left enabled by an earlier
    /// session are released first. Connected -> Configured.
    pub fn configure(&self) -> Result<(), MachineError> {
        let mut g = lock(&self.inner);
        match g.state {
            State::Connected | State::Configured => {}
            ref s => {
                return Err(MachineError::State {
                    op: "configure drivers",
                    state: s.clone(),
                });
            }
        }
        let cfg = g.cfg.clone();
        // Set again below for each driver whose setup succeeds.
        g.stall_detect = vec![false; cfg.steppers.len()];
        // The config's TOFF from here on (`SET_TMC_FIELD` overrides end).
        g.toff = vec![None; cfg.steppers.len()];
        for s in &cfg.steppers {
            // The service thread is locked out meanwhile: keep every
            // device's host-loss timer fed between driver setups.
            if let Err(l) = g.service(&[]) {
                return Err(g.fault_lost(l));
            }
            let dname = cfg.devices[s.motor.device].name.clone();
            let c = &mut g.devs[s.motor.device].client;
            let p = c
                .request::<kiseki_proto::Position>(&GetPosition {
                    motor: s.motor.index,
                })
                .map_err(|e| MachineError::Device {
                    device: dname.clone(),
                    source: e,
                })?;
            if p.is_ok_and(|p| p.enabled) {
                c.enable_motor(s.motor.index, false)
                    .map_err(|e| MachineError::Device {
                        device: dname.clone(),
                        source: e,
                    })?;
            }
            // Read as released, or released and confirmed: the motor fan
            // may run down. (A state that could not be read stays as it was.)
            if p.is_ok() {
                g.peripherals.set_motor(&s.name, false);
            }
            let Some(d) = &s.driver else { continue };
            let si = cfg
                .steppers
                .iter()
                .position(|x| x.name == s.name)
                .unwrap_or(0);
            let Some(settings) = driver_settings(&cfg, &g.kin, si, None, None) else {
                continue;
            };
            let c = &mut g.devs[s.motor.device].client;
            let set = if d.kind == kiseki_config::ModuleKind::Tmc5160 {
                kiseki_host::tmc5160::setup(c, s.motor.index, &settings).map(|_| ())
            } else {
                kiseki_host::tmc2209::setup(c, s.motor.index, &settings).map(|_| ())
            };
            set.map_err(|e| MachineError::DriverSetup {
                stepper: s.name.clone(),
                // The socket hints (jumpers, module kinds) are for
                // TMC2209 modules; they would mislead for a TMC5160.
                source: match &d.socket {
                    _ if d.kind != kiseki_config::ModuleKind::Tmc2209 => e,
                    Some(sock) if s.module.is_some() => socket_hint(sock, d.address, e),
                    Some(sock) => line_hint(sock, d.address, e),
                    None => e,
                },
            })?;
            // What was written: stall detection is on when TCOOLTHRS is
            // not 0. A computed TCOOLTHRS is never 0 (`tmc2209::tstep`
            // clamps to 1..=TSTEP_MAX); 0 is only `driver_settings`' "no
            // constant share" value, which turns DIAG off.
            g.stall_detect[si] = settings.stall.is_some_and(|st| st.tcoolthrs != 0);
        }
        g.drivers_stale = false;
        g.reference_changed(Which::All, MotorChange::DriverSetup);
        g.state = State::Configured;
        Ok(())
    }

    /// Energise every motor and wait the driver settle time.
    /// Configured -> Ready. [`Machine::abort`] during the settle wait
    /// faults the machine (as it does for motion) within one 20 ms step.
    pub fn enable(&self) -> Result<(), MachineError> {
        // A flush point in Ready, as `disable`: the alignment is a move and
        // the group check reads positions at rest.
        if self.state() == State::Ready {
            self.wait_idle()?;
        }
        let mut g = lock(&self.inner);
        match g.state {
            State::Configured | State::Ready => {}
            ref s => {
                return Err(MachineError::State {
                    op: "enable motors",
                    state: s.clone(),
                });
            }
        }
        if g.streaming.is_some() {
            g.require_free("enable motors")?;
        }
        g.begin_op()?;
        let cfg = g.cfg.clone();
        let mut changed = false;
        // Enabled again with every motor on and where the host has it, and
        // no driver reset since its setup: the devices leave such a motor
        // alone, so no reference changes.
        let mut same = g.state == State::Ready;
        // A motor so far was on before this call.
        let mut held = false;
        for i in 0..g.motors.len() {
            let (d, m) = (g.motors[i].device, g.motors[i].index);
            let at = g.devs[d]
                .client
                .request::<kiseki_proto::Position>(&GetPosition { motor: m })
                .ok()
                .and_then(Result::ok);
            let was = at.as_ref().is_some_and(|p| p.enabled);
            same &= was && at.is_some_and(|p| p.position == g.motors[i].raw);
            same = same && g.driver_kept(i);
            // Fan first: a request whose reply is lost may still have
            // energised the driver, so the fan errs on the on side until
            // a confirmed release.
            // A halt (or abort) requested part way: no further driver is
            // energised; those already on stay on, as after any halt.
            if g.abort.load(Ordering::SeqCst) {
                if held || was {
                    // The motors after this one are not checked, and
                    // `recover` takes over whatever position they have.
                    g.zt_skew = None;
                }
                let reason = g.abort_reason("aborted");
                return Err(g.fault_lost(Lost {
                    device: None,
                    reason,
                }));
            }
            let name = g.motors[i].stepper.clone();
            g.peripherals.set_motor(&name, true);
            if let Err(e) = g.devs[d].client.enable_motor(m, true) {
                // Refused part way: release what was enabled, stay put.
                let _ = g.release_all();
                return Err(MachineError::Device {
                    device: cfg.devices[d].name.clone(),
                    source: e,
                });
            }
            changed |= !was;
            held |= was;
            if held && !same {
                // Motors enabled before this call, and not all as the host
                // left them (a host restart with the motors holding, a motor
                // released or moved behind it): how far the Z motors differ
                // is unknown to Z tilt.
                g.zt_skew = None;
            }
        }
        if changed {
            let settle = g.opts.settle;
            let clk = g.clock();
            let t0 = clk.now();
            while clk.elapsed(t0) < settle {
                clk.sleep(Duration::from_millis(20));
                // [`Machine::abort`] (and so `halt`) ends the settle wait:
                // an emergency stop does not sit out the settle time.
                if g.abort.load(Ordering::SeqCst) {
                    let reason = g.abort_reason("aborted");
                    return Err(g.fault_lost(Lost {
                        device: None,
                        reason,
                    }));
                }
                if let Err(l) = g.service(&[]) {
                    return Err(g.fault_lost(l));
                }
            }
        }
        g.state = State::Ready;
        if !same {
            g.reference_changed(Which::All, MotorChange::Enabled);
        }
        self.forget_tail();
        // The grouping as the device holds it (a join of an earlier
        // `enable` whose reply was lost, a device reset), before anything
        // is streamed. Failed: as a failed join below.
        let reread = g.groups_reread();
        if let Err(why) = reread {
            let _ = g.release_all();
            g.homed = [false; 3];
            g.state = State::Configured;
            return Err(MachineError::Refused(format!("enable: {why}")));
        }
        // Put every motor in the middle of its microstep (a physically null
        // move): from then on motors of one axis stay symmetric under
        // direction inversion (see `align`).
        g.align()?;
        // Join every motor group (idempotent for a joined one) and check
        // every member's position: a machine in Ready has every group
        // joined. Refused, unanswered or a member elsewhere: the motors are
        // released and the machine stays Configured.
        if let Err(why) = g.join_all() {
            let _ = g.release_all();
            g.homed = [false; 3];
            g.state = State::Configured;
            return Err(MachineError::Refused(format!("enable: {why}")));
        }
        Ok(())
    }

    /// Release every motor. Homing is lost (released motors can be moved
    /// by hand). Ready -> Configured.
    pub fn disable(&self) -> Result<(), MachineError> {
        self.activity.touch();
        if self.state() == State::Ready {
            self.wait_idle()?;
        }
        let mut g = lock(&self.inner);
        match g.state {
            State::Configured | State::Ready => {}
            ref s => {
                return Err(MachineError::State {
                    op: "disable motors",
                    state: s.clone(),
                });
            }
        }
        if g.streaming.is_some() {
            g.require_free("disable motors")?;
        }
        // Released motors end a calibration session (decision 6 of the
        // daemon calibration proposal): Z can be moved by hand now.
        g.eddy_probe_cal_abort();
        g.release_all().map_err(|(d, e)| MachineError::Device {
            device: d,
            source: e,
        })?;
        g.homed = [false; 3];
        g.state = State::Configured;
        Ok(())
    }

    /// The motor groups in use (the config's groups their device carries):
    /// role, device and whether the host last confirmed it joined. Empty
    /// when no device carries a group (`crate::motor_groups`).
    pub fn motor_groups(&self) -> Vec<MotorGroupStatus> {
        let g = lock(&self.inner);
        g.groups
            .used
            .iter()
            .map(|u| MotorGroupStatus {
                role: u.role.clone(),
                device: g.dname(u.device),
                members: u
                    .members
                    .iter()
                    .map(|&i| g.motors[i].stepper.clone())
                    .collect(),
                joined: u.joined,
            })
            .collect()
    }

    /// Current state.
    pub fn state(&self) -> State {
        lock(&self.inner).state.clone()
    }

    /// Homed axes.
    pub fn homed(&self) -> [bool; 3] {
        lock(&self.inner).homed
    }

    /// Status (state, position, clocks).
    pub fn status(&self) -> Status {
        let mut g = lock(&self.inner);
        g.note_unhomed();
        Self::status_of(&g)
    }

    /// [`Machine::status`] and [`Machine::fans`] in one look, only if the
    /// machine lock is free: `None` while an operation holds it (a homing
    /// approach, the enable settle, a recover). Never waits: for a
    /// publisher that must not stall behind a long operation.
    pub fn try_status(&self) -> Option<(Status, Vec<crate::FanStatus>)> {
        let mut g = self.inner.try_lock()?;
        g.note_unhomed();
        Some((Self::status_of(&g), g.peripherals.fan_status()))
    }

    fn status_of(g: &Inner) -> Status {
        let now = g.clock().now();
        // Where the motors are now (from the streams while a run streams),
        // read once for the stepper lines, the motor position and the
        // mesh readout alike.
        let raws: Vec<RawPosition> = (0..g.motors.len()).map(|i| g.live_raw(i)).collect();
        let live = {
            let mm: Vec<f64> = g
                .motors
                .iter()
                .zip(&raws)
                .map(|(m, &r)| m.mm_at(r))
                .collect();
            // `None`: the kinematics has no toolhead position for these
            // motors; every axis then reports no position, as unhomed.
            g.kin.toolhead_from_motors(&mm)
        };
        // The logical toolhead (the bed mesh removed) from the same live
        // snapshot: what `Machine::position` reads, so the model's
        // `toolhead.live_position` and the state document's
        // `machine.position` follow the nozzle mid-move, not the frozen
        // whole-microstep position a run started from.
        let logical = live.map(|l| g.to_logical4([l[0], l[1], l[2], 0.0]));
        let known = |p: Option<[f64; 3]>| [0, 1, 2].map(|i| p.filter(|_| g.homed[i]).map(|p| p[i]));
        Status {
            offsets: g.offset_statuses(),
            state: g.state.clone(),
            homed: g.homed,
            position: known(logical.map(|l| [l[0], l[1], l[2]])),
            devices: g
                .devs
                .iter()
                .enumerate()
                .map(|(i, d)| DeviceStatus {
                    name: g.cfg.devices[i].name.clone(),
                    board: g.cfg.devices[i].board.id.clone(),
                    ppm: d.clock.ppm(),
                    uncertainty: d.clock.uncertainty(now),
                    samples: d.clock.len(),
                    link_failed: g.hub.link_failed(i),
                    image_id: d
                        .client
                        .identity()
                        .map_or(kiseki_proto::ImageId::NONE, |id| id.image_id),
                    build_hash: d.info.board_hash,
                    link: g.hub.link_stats(i).unwrap_or_default(),
                })
                .collect(),
            clock_samples: g.clock_samples,
            release_in: g.release_at().map(|at| at.saturating_duration_since(now)),
            fault_released: g.release_started_at.is_some() && g.fault_released_at.is_some(),
            faulted_since: g
                .faulted_at
                .filter(|_| matches!(g.state, State::Faulted(_))),
            release_started_at: g.release_started_at,
            fault_released_at: g.fault_released_at,
            unreleased: (0..g.devs.len())
                .filter(|&i| g.release_started_at.is_some() && g.release[i] != DevRelease::Done)
                .map(|i| g.cfg.devices[i].name.clone())
                .collect(),
            idle_timeout: g.cfg.machine.idle_timeout,
            idle_release_in: g.idle_at().map(|at| at.saturating_duration_since(now)),
            idle_released_at: g.idle.released_at,
            idle_release_errors: g.idle.release_errors.clone(),
            heaters: g.peripherals.status(),
            sensors: g.peripherals.sensor_status(),
            leds: g.peripherals.led_status(),
            neopixels: g.peripherals.pixels.iter().map(|p| p.status()).collect(),
            mesh: g.mesh.clone().map(|m| (m, g.comp().is_some())),
            last_probe: g.last_probe.clone(),
            motors: Self::motors_of(g, &raws),
            // One snapshot of the live motor positions for both: the mesh
            // readout is for the position shown, also mid-move.
            motor_position: known(live),
            mesh_readout: live.and_then(|l| g.mesh_readout_at(l)),
            limits: g.toolhead,
            shapers: Shapers {
                x: g.shaping.x,
                y: g.shaping.y,
            },
        }
    }

    fn motors_of(g: &Inner, raws: &[RawPosition]) -> Vec<MotorPosition> {
        g.motors
            .iter()
            .zip(raws)
            .enumerate()
            .map(|(i, (m, &r))| MotorPosition {
                stepper: m.stepper.clone(),
                device: g.cfg.devices[m.device].name.clone(),
                index: m.index,
                usteps: (r >> kiseki_motion_eval::FRAC_BITS) as i64,
                mm: m.mm_at(r),
                reference_epoch: g.refs.epoch(i),
            })
            .collect()
    }

    /// Toolhead and motor positions.
    pub fn position(&self) -> Position {
        let mut g = lock(&self.inner);
        g.note_unhomed();
        // While a run streams, where the motors are now (from the streams
        // and the clock models); otherwise where they stand.
        let raws: Vec<RawPosition> = (0..g.motors.len()).map(|i| g.live_raw(i)).collect();
        let mm: Vec<f64> = g
            .motors
            .iter()
            .zip(&raws)
            .map(|(m, &r)| m.mm_at(r))
            .collect();
        // Logical: the bed mesh in force removed. `None` (no toolhead
        // position for these motors): every axis reports none, as unhomed.
        let p = g
            .kin
            .toolhead_from_motors(&mm)
            .map(|p| g.to_logical4([p[0], p[1], p[2], 0.0]));
        Position {
            toolhead: [0, 1, 2].map(|i| p.filter(|_| g.homed[i]).map(|p| p[i])),
            homed: g.homed,
            motors: Self::motors_of(&g, &raws),
        }
    }

    /// The motor microsteps a toolhead position maps to (what a move to
    /// `p` ends at), per motor in config order. Refused where the
    /// kinematics cannot reach `p`.
    pub fn motor_targets(&self, p: [f64; 3]) -> Result<Vec<i64>, MachineError> {
        let g = lock(&self.inner);
        let p = g.comp().map_or(p, |m| m.to_motor(p));
        let mm = g.motors_for(p, None)?;
        Ok(g.motors
            .iter()
            .zip(mm)
            .map(|(m, v)| m.target_for(v).0)
            .collect())
    }

    /// Force-move (G-code `FORCE_MOVE X= Y= Z=`, `machine force-move`,
    /// daemon `machine.force_move`): move the motors by the relative
    /// distances `d` (mm, absent axes stay) in one straight line, whether
    /// or not the axes are homed. No limit, budget or direction check
    /// applies (user decision 2026-12-02): the user answers for where the
    /// toolhead goes. Every axis given a nonzero distance becomes unhomed.
    /// Speed `speed` mm/s (finite and positive, else refused; default
    /// [`FORCE_MOVE_SPEED`]) capped by the configured velocity and
    /// acceleration limits. X/Y are still refused during an eddy probe
    /// calibration session (the sweep runs at the calibration X/Y).
    pub fn force_move(
        &self,
        d: [Option<f64>; 3],
        speed: Option<f64>,
    ) -> Result<MoveReport, MachineError> {
        // Busy by itself (the idle timeout): it may run with the machine
        // lock free, and a caller need not hold the machine busy.
        let _busy = self.hold_busy();
        let speed = match speed {
            None => FORCE_MOVE_SPEED,
            Some(s) if s.is_finite() && s > 0.0 => s,
            Some(s) => {
                return Err(MachineError::Refused(format!(
                    "force-move speed={s}: must be a finite speed above 0 mm/s"
                )));
            }
        };
        let mut v = [0.0; 3];
        for a in Axis::ALL {
            if let Some(x) = d[a.index()] {
                if !x.is_finite() {
                    return Err(MachineError::Refused(format!(
                        "force-move {}={x}: not a number",
                        a.name()
                    )));
                }
                v[a.index()] = x;
            }
        }
        self.wait_idle()?;
        let mut g = lock(&self.inner);
        g.require_ready("force-move")?;
        g.begin_op()?;
        g.eddy_probe_refuse_xy("force-move", v[0] != 0.0 || v[1] != 0.0)?;
        self.forget_tail();
        g.force_move(v, speed)
    }

    /// Move one stepper by itself (G-code `FORCE_MOVE STEPPER= DISTANCE=`,
    /// daemon `machine.force_move`): `distance` mm along the axis it
    /// drives, + in the axis's + direction, the axis's other motors
    /// standing still. Homed or not and without limit checks, as
    /// [`Machine::force_move`]; the axis becomes unhomed. Refused for a
    /// stepper that drives no axis or more than one (a CoreXY belt motor),
    /// and beyond [`STEPPER_MOVE_MAX`] where the axis has other motors: it
    /// racks the mechanics. `speed` mm/s, default [`STEPPER_MOVE_SPEED`].
    /// Returns the axis and what the motor moved, mm (whole microsteps). A
    /// Z motor's move counts as a levelling correction (`max-skew`).
    pub fn force_move_stepper(
        &self,
        stepper: &str,
        distance: f64,
        speed: Option<f64>,
    ) -> Result<(Axis, f64), MachineError> {
        const WHAT: &str = "force-move";
        let _busy = self.hold_busy();
        let speed = speed.unwrap_or(STEPPER_MOVE_SPEED);
        if !(speed.is_finite() && speed > 0.0) {
            return Err(MachineError::Refused(format!(
                "{WHAT} speed={speed}: must be a finite speed above 0 mm/s"
            )));
        }
        if !distance.is_finite() {
            return Err(MachineError::Refused(format!(
                "{WHAT} distance={distance}: not a number"
            )));
        }
        self.wait_idle()?;
        let mut g = lock(&self.inner);
        g.require_ready(WHAT)?;
        g.begin_op()?;
        // A calibration sweep needs the gantry as it stands.
        g.eddy_probe_refuse_xy(WHAT, true)?;
        self.forget_tail();
        g.last_dir = None;
        g.seg_budget.reset();
        g.force_move_stepper(stepper, distance, speed)
    }

    /// Show which motor `stepper` is and which way it turns (G-code
    /// `STEPPER_BUZZ`): five times 1 mm in its axis's + direction and
    /// back at [`STEPPER_MOVE_SPEED`], then 750 ms of rest, every other
    /// motor holding. A motor that drives no axis or several goes in its own
    /// positive direction. It ends on the microstep it began on, so every
    /// axis keeps its homing. Motors that are off are all switched on first
    /// and stay on: `true`.
    pub fn stepper_buzz(&self, stepper: &str) -> Result<bool, MachineError> {
        const WHAT: &str = "stepper-buzz";
        let _busy = self.hold_busy();
        let off = {
            let g = lock(&self.inner);
            // Before any motor is switched on.
            g.stepper_named(WHAT, stepper)?;
            g.eddy_probe_refuse_xy(WHAT, true)?;
            g.state == State::Configured
        };
        if off {
            self.enable()?;
        }
        self.wait_idle()?;
        let mut g = lock(&self.inner);
        g.require_ready(WHAT)?;
        if !off {
            // `enable` began one: an abort since then stays seen.
            g.begin_op()?;
            g.eddy_probe_refuse_xy(WHAT, true)?;
        }
        self.forget_tail();
        g.last_dir = None;
        g.seg_budget.reset();
        g.stepper_buzz(stepper)?;
        Ok(off)
    }

    /// Move the toolhead in a straight line to `target` (absent axes keep
    /// their position) at `feed` mm/s (capped by the limits), from rest to
    /// rest. Every moved axis must be homed and the target inside the axis
    /// limits. A move the machine makes itself (not G-code): planned with
    /// the config's toolhead limits, never a `SET_VELOCITY_LIMIT` override,
    /// with or without a bed mesh in force.
    pub fn move_to(&self, target: [Option<f64>; 3], feed: f64) -> Result<MoveReport, MachineError> {
        // Busy by itself (the idle timeout): it may run with the machine
        // lock free, and a caller need not hold the machine busy.
        let _busy = self.hold_busy();
        if !(feed.is_finite() && feed > 0.0) {
            return Err(MachineError::Refused(format!(
                "feed rate {feed} mm/s: must be a positive number"
            )));
        }
        // A flush point: queued motion runs to its end first.
        self.wait_idle()?;
        let mut g = lock(&self.inner);
        g.require_ready("move")?;
        g.begin_op()?;
        let cur = g.toolhead()?;
        let lc = g.to_logical4([cur[0], cur[1], cur[2], 0.0]);
        let mut p = [lc[0], lc[1], lc[2]];
        let mut unhomed = String::new();
        for a in Axis::ALL {
            let i = a.index();
            if let Some(v) = target[i] {
                let ac = g.cfg.axis(a);
                if !v.is_finite() || v < ac.min || v > ac.max {
                    return Err(MachineError::OutOfLimits {
                        axis: a,
                        value: v,
                        min: ac.min,
                        max: ac.max,
                    });
                }
                if !g.homed[i] && (v - cur[i]).abs() > 1e-9 {
                    unhomed.push_str(a.name());
                }
                p[i] = v;
            }
        }
        if !unhomed.is_empty() {
            return Err(MachineError::NotHomed {
                axes: unhomed.to_uppercase(),
            });
        }
        g.eddy_probe_refuse_xy("move", (0..2).any(|i| (p[i] - lc[i]).abs() > 1e-9))?;
        let homed = g.homed;
        self.forget_tail();
        if g.comp().is_some() {
            // A bed mesh is in force: the compensated path is a polyline,
            // which the print-time queue streams (one rest-to-rest run).
            let clk = g.clock();
            let start = clk.now();
            let lcur = g.to_logical4(g.pose()?);
            drop(g);
            let d = (0..3).map(|i| (p[i] - lcur[i]).powi(2)).sum::<f64>().sqrt();
            // Not a G-code move: the config's toolhead limits, as without
            // a mesh (user decision 2026-12-03).
            self.queue_move_with(
                target,
                None,
                feed,
                Some(ToolheadLimits::of_config(&self.cfg)),
            )?;
            self.wait_idle()?;
            return Ok(MoveReport {
                distance: d,
                duration: clk.elapsed(start).as_secs_f64(),
                start_at: start,
                motors: Vec::new(),
                rounding_bound: 0.0,
                start_uncertainty: Vec::new(),
            });
        }
        g.move_toolhead(cur, p, feed, None, homed)
    }

    /// Queue a straight move of the toolhead to `target` (absent axes keep
    /// their queued position) with the extruder going to `e` (machine-frame
    /// filament mm; `None`: no extrusion) at `feed` mm/s along the path (the
    /// filament speed for an extrude-only move), within every limit. It
    /// returns once the move is queued: the motion thread plans it with
    /// lookahead and streams it continuously with its neighbours
    /// (`docs/host-architecture.md`, "Print-time queue"). Blocks while the
    /// queue is full ([`Machine::wait_queue_room`] waits for room in
    /// bounded steps instead). A refusal (limits, not homed, bad numbers, cold
    /// extrusion) queues nothing and leaves queued motion running to its
    /// end at rest. One command thread is assumed. Planned with the
    /// toolhead limits in force ([`Machine::set_toolhead_limits`]).
    pub fn queue_move(
        &self,
        target: [Option<f64>; 3],
        e: Option<f64>,
        feed: f64,
    ) -> Result<(), MachineError> {
        self.queue_move_with(target, e, feed, None)
    }

    /// [`Machine::queue_move`] with these toolhead limits (`None`: the ones
    /// in force).
    fn queue_move_with(
        &self,
        target: [Option<f64>; 3],
        e: Option<f64>,
        feed: f64,
        limits: Option<ToolheadLimits>,
    ) -> Result<(), MachineError> {
        if !(feed.is_finite() && feed > 0.0) {
            return Err(MachineError::Refused(format!(
                "feed rate {feed} mm/s: must be a positive number"
            )));
        }
        // Planned again when the shaping settings changed between planning
        // and queueing (another thread's setter): a move never runs under
        // settings it was not planned for.
        loop {
            if self.queue_move_once(target, e, feed, limits)? {
                return Ok(());
            }
        }
    }

    /// One attempt of [`Machine::queue_move`]; `false`: the shaping
    /// settings changed meanwhile, what is left of the move was not queued.
    fn queue_move_once(
        &self,
        target: [Option<f64>; 3],
        e: Option<f64>,
        feed: f64,
        limits: Option<ToolheadLimits>,
    ) -> Result<bool, MachineError> {
        let (specs, g0, sg, corner) = {
            let mut g = lock(&self.inner);
            g.require_ready("move")?;
            let (g0, sg) = {
                let s = self.queue.lock();
                (s.fault_gen, s.shaping_gen)
            };
            if !g.engine.active() && self.queue.lock().idle {
                g.begin_op()?;
                // Nothing queued, nothing on the devices: the move starts
                // from rest with every segment budget full.
                g.seg_budget.reset();
            }
            // The queued end in the motor frame, and logically (the mesh
            // in force removed).
            let from_motor = g.queued_pose()?;
            let from = g.to_logical4(from_motor);
            let mut to = from;
            let mut unhomed = String::new();
            for a in Axis::ALL {
                let i = a.index();
                if let Some(v) = target[i] {
                    let ac = g.cfg.axis(a);
                    if !v.is_finite() || v < ac.min || v > ac.max {
                        return Err(MachineError::OutOfLimits {
                            axis: a,
                            value: v,
                            min: ac.min,
                            max: ac.max,
                        });
                    }
                    if !g.homed[i] && (v - from[i]).abs() > 1e-9 {
                        unhomed.push_str(a.name());
                    }
                    to[i] = v;
                }
            }
            if !unhomed.is_empty() {
                return Err(MachineError::NotHomed {
                    axes: unhomed.to_uppercase(),
                });
            }
            g.eddy_probe_refuse_xy("move", (0..2).any(|i| (to[i] - from[i]).abs() > 1e-9))?;
            if let Some(e) = e {
                if !e.is_finite() || e.abs() > 1e9 {
                    return Err(MachineError::Refused(format!("bad extruder position {e}")));
                }
                to[3] = e;
            }
            let k = limits.unwrap_or(g.toolhead);
            let corner = k.cornering(&g.cfg, self.cornering);
            // A move not queued after all (a fault, or the shaping changed
            // meanwhile, which happens only with the queue idle, where the
            // retry resets the budget) leaves its charge: the budget only
            // errs low.
            let specs = g.compensated_specs(from_motor, from, to, feed, k, &corner)?;
            (specs, g0, sg, corner)
        };
        for m in specs {
            if !self.push_move(m, g0, sg, corner)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Queue one planned motor-frame move, in pieces when it feeds
    /// filament for long.
    fn push_move(
        &self,
        m: MoveSpec,
        g0: u64,
        sg: u64,
        corner: Cornering,
    ) -> Result<bool, MachineError> {
        // A long move that feeds filament is queued in pieces of at most
        // `EXTRUDE_PIECE` (same line and limits, full speed across the
        // joins): the commit-time cold-extrusion guard then checks again
        // at least that often while it runs.
        let de = m.end[3] - m.start[3];
        let n = if de > 1e-12 && m.kind == crate::lookahead::Kind::Move {
            (m.length / m.v_max / EXTRUDE_PIECE.as_secs_f64())
                .ceil()
                .clamp(1.0, 1e6) as usize
        } else {
            1
        };
        if n == 1 {
            return self.push_with(Item::Move(m), g0, Some(sg), corner);
        }
        let mut from = m.start;
        for k in 1..=n {
            let to = if k == n {
                m.end
            } else {
                m.pose_at(m.length * k as f64 / n as f64)
            };
            if let Some(mut p) = MoveSpec::line(from, to, m.v_max, m.accel) {
                p.dir = m.dir;
                // The first piece starts as the move does; the others
                // continue it straight (learned as smooth).
                p.seg_class = if k == 1 {
                    m.seg_class
                } else {
                    m.seg_class.continued()
                };
                if !self.push_with(Item::Move(p), g0, Some(sg), corner)? {
                    return Ok(false);
                }
            }
            from = to;
        }
        Ok(true)
    }

    /// Queue a dwell (G4): the toolhead comes to rest at the end of the
    /// moves queued before, stays there `d`, then continues. The command
    /// thread does not wait.
    pub fn queue_dwell(&self, d: Duration) -> Result<(), MachineError> {
        let (pose, g0) = {
            let mut g = lock(&self.inner);
            g.require_ready("dwell")?;
            // As for a move: an abort requested while the queue was idle
            // is dropped (it would otherwise end this dwell at once).
            if !g.engine.active() && self.queue.lock().idle {
                g.begin_op()?;
                g.seg_budget.reset();
            }
            let pose = g.queued_pose()?;
            g.charge_dwell(pose, d.as_secs_f64());
            (pose, self.queue.lock().fault_gen)
        };
        self.push(Item::Move(MoveSpec::dwell(pose, d.as_secs_f64())), g0, None)
            .map(|_| ())
    }

    /// End the dwell (G4) being waited out now and go on with what is
    /// queued after it: nothing is dropped, no fault (`machine.skip_dwell`,
    /// user decision 2026-12-03). An idle dwell ends at once; a dwell
    /// inside a run of moves (committed in parts as print time reaches
    /// it) ends after its committed part, within about half a second. A
    /// dwell not yet reached is not touched. Heat waits and other
    /// waits are untouched. Returns whether a dwell was being waited out;
    /// with none it does nothing and does not arm itself for a later one.
    pub fn skip_dwell(&self) -> bool {
        let now = self.clock.now();
        let mut s = self.queue.lock();
        if !(s.dwelling || s.dwell_from.is_some_and(|t| now >= t)) {
            return false;
        }
        s.skip_dwell = true;
        s.kicked = true;
        drop(s);
        self.queue.notify_all();
        true
    }

    /// Run `f` on the motion thread when print time reaches the end of the
    /// move queued before it, `lead` early (the print-time hook; `f` gets
    /// the exact instant in [`crate::ActionContext::at`]). With nothing
    /// queued it runs at once. Thermal and fan commands use it to take
    /// effect at the right point of the print; M400 uses it to wait.
    pub fn queue_action(&self, lead: Duration, f: PrintAction) -> Result<(), MachineError> {
        // The Ready check and the fault generation are read together under
        // the machine lock (every fault bumps the generation under it): an
        // item checked before a fault can never be queued after it.
        let g0 = {
            let g = lock(&self.inner);
            g.require_ready("queue an action")?;
            self.queue.lock().fault_gen
        };
        self.push(Item::Action(lead, f), g0, None).map(|_| ())
    }

    /// How many times queued motion was dropped (every fault, every clean
    /// queue stop: an abort during a dwell, [`Machine::stop_motion`], a
    /// cold-extrusion stop) since start. A caller that keeps state about
    /// what it queued (firmware retraction) compares it to know that some
    /// of it may never have run, whoever got the error.
    pub fn motion_drops(&self) -> u64 {
        self.queue.lock().fault_gen
    }

    /// How many times the idle timeout released the machine since start
    /// (no lock). A caller that keeps state about the motors (firmware
    /// retraction) starts over when it moves, as after `M84`.
    pub fn idle_releases(&self) -> u64 {
        self.activity.releases()
    }

    /// Wait until everything queued has run and the toolhead is at rest
    /// (M400; also the flush before homing and single moves). Errors when
    /// queued motion was dropped by a fault meanwhile.
    pub fn wait_idle(&self) -> Result<(), MachineError> {
        let t = self.begin_drain()?;
        let Some((g0, fired)) = t.mark.clone() else {
            return Ok(());
        };
        loop {
            let r = self.queue.wait_timeout(Duration::from_millis(100), |s| {
                if s.fault_gen != g0 {
                    return Some(Err(s.gen_error()));
                }
                (s.idle && s.pending.is_empty() && fired.load(Ordering::Relaxed)).then_some(Ok(()))
            });
            match r {
                Some(r) => return r,
                None => Self::drain_state(self.state())?,
            }
        }
    }

    /// The first half of [`Machine::wait_idle`], for a caller that must not
    /// block (a range wait, an interpreter that polls stops): flush the
    /// queue and put a mark after everything queued so far. Poll the
    /// ticket with [`Machine::poll_drain`]. A queue stop reported since the
    /// last queue call, or a fault, is the error.
    pub fn begin_drain(&self) -> Result<DrainTicket, MachineError> {
        let g0 = {
            let g = lock(&self.inner);
            if let State::Faulted(r) = &g.state {
                return Err(MachineError::Faulted(r.clone()));
            }
            let mut s = self.queue.lock();
            if let Some(m) = s.stopped.take() {
                return Err(MachineError::Stopped(m));
            }
            if s.idle && s.pending.is_empty() {
                return Ok(DrainTicket { mark: None });
            }
            s.flush = true;
            s.fault_gen
        };
        // The M400 mark goes through the print-time hook.
        let fired = Arc::new(AtomicBool::new(false));
        {
            let (f, q) = (fired.clone(), self.queue.clone());
            let mark: PrintAction = Box::new(move |_| {
                f.store(true, Ordering::Relaxed);
                q.notify_all();
                Ok(())
            });
            let mut s = self.queue.lock();
            s.pending.push_back(Item::Action(Duration::ZERO, mark));
            s.kicked = true;
            s.idle = false;
        }
        self.queue.notify_all();
        Ok(DrainTicket {
            mark: Some((g0, fired)),
        })
    }

    /// Whether the work queued before `t` was made has run and the
    /// toolhead is at rest; never blocks. Errors as [`Machine::wait_idle`]:
    /// the queue was stopped or faulted since (its fault generation
    /// moved), or the machine is Faulted or Shut down.
    pub fn poll_drain(&self, t: &DrainTicket) -> Result<bool, MachineError> {
        let Some((g0, fired)) = &t.mark else {
            return Ok(true);
        };
        {
            let mut s = self.queue.lock();
            if s.fault_gen != *g0 {
                return Err(s.gen_error());
            }
            if s.idle && s.pending.is_empty() && fired.load(Ordering::Relaxed) {
                return Ok(true);
            }
        }
        Self::drain_state(self.state())?;
        Ok(false)
    }

    fn drain_state(state: State) -> Result<(), MachineError> {
        match state {
            State::Shutdown => Err(MachineError::State {
                op: "wait for queued motion",
                state: State::Shutdown,
            }),
            State::Faulted(r) => Err(MachineError::Faulted(r)),
            _ => Ok(()),
        }
    }

    /// Where the toolhead (x, y, z, machine frame) and the extruder (e,
    /// filament mm) will be once everything queued has run (the queued view
    /// of `docs/config.md`; M114).
    /// Errors while Faulted or shut down: the queue was dropped and the
    /// motors are not re-read until `recover`.
    pub fn queued_pose(&self) -> Result<[f64; 4], MachineError> {
        let g = lock(&self.inner);
        match &g.state {
            State::Faulted(r) => Err(MachineError::Faulted(r.clone())),
            State::Shutdown => Err(MachineError::State {
                op: "query the position",
                state: State::Shutdown,
            }),
            _ => Ok(g.to_logical4(g.queued_pose()?)),
        }
    }

    /// Stop queued motion cleanly (a job cancel): nothing still pending
    /// runs, the uncommitted lookahead window is replaced by the shortest
    /// stop along the queued path, and this returns once the toolhead is at
    /// rest. The machine stays Ready and homed; the queued view is where the
    /// toolhead stopped. Queued actions not yet fired (M104, M106) are
    /// dropped with the motion. Nothing queued: returns at once. Errors
    /// when the machine faults meanwhile or a cold-extrusion stop came
    /// first (its message).
    ///
    /// The committed motion still runs first, and moves are committed
    /// whole: the move under way finishes, and one more if the stop lands
    /// within the commit horizon of its end. On long slow moves that is
    /// tens of seconds; during the last queued move nothing is stopped.
    /// Decided (user, 2026-12-15, K-825 won't do); the emergency stop,
    /// [`Machine::halt`], is the one that halts at once.
    pub fn stop_motion(&self, reason: &str) -> Result<(), MachineError> {
        {
            let g = lock(&self.inner);
            g.require_ready("stop motion")?;
            let mut s = self.queue.lock();
            if s.idle && s.pending.is_empty() {
                return Ok(());
            }
            s.stop_req = Some(reason.to_string());
            s.kicked = true;
        }
        self.queue.notify_all();
        match self.wait_idle() {
            Ok(()) => Ok(()),
            Err(MachineError::Stopped(m)) if m.starts_with("motion stopped:") => self.wait_idle(),
            Err(e) => Err(e),
        }
    }

    /// The input shaping and pressure advance settings in force.
    pub fn shaping(&self) -> crate::Shaping {
        lock(&self.inner).shaping
    }

    /// The limits planning applies because of the shaping settings in
    /// force (none without shaping).
    pub fn shaped_limits(&self) -> ShapedLimits {
        let g = lock(&self.inner);
        let (axis_velocity, axis_accel) = g
            .mixed_axis_caps()
            .unwrap_or(([f64::INFINITY; 3], [f64::INFINITY; 3]));
        ShapedLimits {
            axis_velocity,
            axis_accel,
            advance: g.advance_limits(),
        }
    }

    /// The toolhead limits in force for moves planned from now on
    /// (`SET_VELOCITY_LIMIT`).
    pub fn toolhead_limits(&self) -> ToolheadLimits {
        lock(&self.inner).toolhead
    }

    /// Set the toolhead limits for moves queued after this call; moves
    /// already queued keep the limits they were planned with (the
    /// committed prefix never changes). Each value is capped at the
    /// config's (returned: the limits now in force). Velocity and accel
    /// must be positive and finite, the square-corner velocity finite and
    /// not negative; an error changes nothing. Does not wait.
    pub fn set_toolhead_limits(
        &self,
        want: ToolheadLimits,
    ) -> Result<ToolheadLimits, MachineError> {
        let ok = |v: f64, zero: bool| v.is_finite() && (v > 0.0 || (zero && v == 0.0));
        if !(ok(want.velocity, false)
            && ok(want.accel, false)
            && ok(want.square_corner_velocity, true))
        {
            return Err(MachineError::Refused(format!(
                "toolhead limits {want:?}: velocity and accel must be positive, the square-corner velocity not negative"
            )));
        }
        let c = ToolheadLimits::of_config(&self.cfg);
        let now = ToolheadLimits {
            velocity: want.velocity.min(c.velocity),
            accel: want.accel.min(c.accel),
            square_corner_velocity: want.square_corner_velocity.min(c.square_corner_velocity),
        };
        lock(&self.inner).toolhead = now;
        Ok(now)
    }

    /// Back to the config's toolhead limits (job start and end).
    pub fn reset_toolhead_limits(&self) {
        lock(&self.inner).toolhead = ToolheadLimits::of_config(&self.cfg);
    }

    /// The last move queued: (cruise speed limit mm/s, acceleration
    /// mm/s^2, entry junction limit mm/s) it was planned with; `None`
    /// before the first. For tests and diagnostics.
    pub fn last_queued_limits(&self) -> Option<(f64, f64, f64)> {
        self.queue
            .lock()
            .last
            .as_ref()
            .map(|m| (m.v_max, m.accel, m.v_junction))
    }

    /// The last move queued, as `(n, cruise)`: `n` counts every move
    /// queued since start (a reader compares it with the count it saw
    /// before, to know whether the move is one queued after that point);
    /// `cruise` is that move's cruise speed limit, mm/s, as it was queued
    /// (the requested feed after every per-move cap: toolhead, axis,
    /// shaping, extruder, pressure advance, step rate and segment rate
    /// limits; `Machine::move_spec`). Lookahead never raises it; a move
    /// too short to reach it peaks lower, which this does not show.
    /// `cruise` is `None` before the first move and after anything that
    /// forgets the queue's tail (a fault, homing, a single move,
    /// recovery). A clean stop keeps the last move that still runs.
    pub fn last_queued_move(&self) -> (u64, Option<f64>) {
        let s = self.queue.lock();
        (s.moves_queued, s.last.as_ref().map(|m| m.v_max))
    }

    /// The input shapers of X and Y in force (to give back to
    /// [`Machine::restore_shaping`] later).
    pub fn shapers(&self) -> Shapers {
        let g = lock(&self.inner);
        Shapers {
            x: g.shaping.x,
            y: g.shaping.y,
        }
    }

    /// Put back the input shapers `saved` (a job's end).
    /// Pressure advance is not
    /// touched. Equal to those in force: nothing to do. With nothing
    /// queued and nothing running (always so after a finished job's
    /// drain, a cancel, a fault or an emergency stop) the settings are
    /// replaced at once, in any machine state, Faulted and Shutdown
    /// included: nothing moves, no state changes, no fault is cleared,
    /// and a stop left from an abort stays for the next queue call (this
    /// does not go through [`Machine::begin_drain`]). Otherwise it asks
    /// for a flush and waits until the queue is empty, looking again
    /// every 100 ms: queued motion ends by running out, by a stop or by a
    /// fault (which drops it; the host stall watchdog faults a queue that
    /// stops making progress), and the settings are replaced then. Errors
    /// only when motion is still queued in a Shutdown machine (cannot
    /// happen: shutdown drops the queue).
    pub fn restore_shaping(&self, saved: Shapers) -> Result<(), MachineError> {
        loop {
            {
                let mut g = lock(&self.inner);
                if g.shaping.x == saved.x && g.shaping.y == saved.y {
                    return Ok(());
                }
                let mut s = self.queue.lock();
                if !g.engine.active() && s.pending.is_empty() {
                    g.shaping.x = saved.x;
                    g.shaping.y = saved.y;
                    s.e_jump = g.advance_junction();
                    s.advance_change = None;
                    // A move being planned on another thread right now is
                    // planned again under the restored shapers.
                    s.shaping_gen += 1;
                    return Ok(());
                }
                if g.state == State::Shutdown {
                    return Err(MachineError::State {
                        op: "restore the input shapers",
                        state: State::Shutdown,
                    });
                }
                s.flush = true;
                s.kicked = true;
            }
            self.queue.notify_all();
            let _ = self.queue.wait_timeout(Duration::from_millis(100), |s| {
                (s.idle && s.pending.is_empty()).then_some(())
            });
        }
    }

    /// Set (or with `None` remove) the input shaper of axis X or Y. A
    /// value equal to the one in force changes nothing and does not wait;
    /// otherwise waits for queued motion to end first (the toolhead comes
    /// to rest): a shaper never changes inside a run (bean ksk-9ubx: only
    /// pressure advance does).
    pub fn set_input_shaper(
        &self,
        axis: Axis,
        shaper: Option<kiseki_config::ShaperConfig>,
    ) -> Result<(), MachineError> {
        if axis == Axis::Z {
            return Err(MachineError::Refused(
                "input shaping is for the X and Y axes".into(),
            ));
        }
        if let Some(s) = &shaper {
            s.check().map_err(MachineError::Refused)?;
        }
        self.set_shaping("input shaper", |sh| {
            match axis {
                Axis::X => sh.x = shaper,
                _ => sh.y = shaper,
            }
            Ok(())
        })
    }

    /// [`Machine::set_input_shaper`], also written to the saved data: the
    /// file. In force is what the next start loads (the figures as the
    /// config line has them). The save is checked before anything changes;
    /// when the write itself fails the shaper is put back.
    pub fn save_input_shaper(
        &self,
        axis: Axis,
        shaper: &kiseki_config::ShaperConfig,
    ) -> Result<std::path::PathBuf, MachineError> {
        if axis == Axis::Z {
            return Err(MachineError::Refused(
                "input shaping is for the X and Y axes".into(),
            ));
        }
        shaper.check().map_err(MachineError::Refused)?;
        let refused = |e| MachineError::Refused(format!("the shaper cannot be saved: {e}"));
        let cfg = self.config();
        kiseki_config::saved_data::check_writable(&cfg.saved_data).map_err(refused)?;
        let (new, edit) = cfg
            .with_saved_shaper(axis, &crate::resonance::shaper_line(shaper))
            .map_err(refused)?;
        let of = |s: crate::Shaping| if axis == Axis::X { s.x } else { s.y };
        let old = of(self.shaping());
        self.set_input_shaper(axis, Some(new))?;
        if let Err(e) = edit.write() {
            let back = match self.set_input_shaper(axis, old) {
                Ok(()) => "the shaper is as before".to_string(),
                Err(e) => format!("and the shaper before could not be put back ({e})"),
            };
            return Err(MachineError::Refused(format!(
                "the shaper was not saved: {e}; {back}"
            )));
        }
        let mut g = lock(&self.inner);
        self.change_config(&mut g, |c| c.axes[axis.index()].input_shaper = Some(new));
        Ok(edit.path)
    }

    /// Set pressure advance (`advance` s, 0 turns it off) and/or its
    /// smoothing window (`smooth_time` s); `None` keeps a value. Values
    /// equal to those in force change nothing. Otherwise the new values
    /// apply to the moves queued after the call, without waiting, when
    /// the run under way can take them at a move boundary
    /// ([`crate::Shaping::live_change`]: advance or shaping is already on
    /// and the new smooth time is at most twice the run's common delay);
    /// else the call waits for queued motion to end first, as before.
    pub fn set_pressure_advance(
        &self,
        advance: Option<f64>,
        smooth_time: Option<f64>,
    ) -> Result<(), MachineError> {
        if self
            .active_toolhead()
            .and_then(|t| t.extruder.as_ref())
            .is_none()
        {
            return Err(MachineError::Refused(
                "pressure advance needs an extruder (a toolhead's `extruder` in the printer config)"
                    .into(),
            ));
        }
        self.set_shaping("pressure advance", |sh| {
            let k = advance.unwrap_or(sh.advance);
            let w = smooth_time.unwrap_or(sh.smooth_time);
            kiseki_config::check_pressure_advance(k, w).map_err(MachineError::Refused)?;
            sh.advance = k;
            sh.smooth_time = w;
            Ok(())
        })
    }

    /// Apply `change` to the shaping settings: checked first (an error
    /// changes nothing and does not wait), nothing to do when it changes
    /// nothing, else at rest with nothing queued.
    fn set_shaping(
        &self,
        what: &str,
        change: impl Fn(&mut crate::Shaping) -> Result<(), MachineError>,
    ) -> Result<(), MachineError> {
        let mut want = self.shaping();
        change(&mut want)?;
        if want == self.shaping() {
            return Ok(());
        }
        {
            // Inside a run, at a move boundary, without a stop (ksk-9ubx).
            let mut g = lock(&self.inner);
            let busy = g.engine.active() || !self.queue.lock().pending.is_empty();
            let mut next = g.shaping;
            change(&mut next)?;
            if busy && g.shaping.live_change(&next) {
                let mut s = self.queue.lock();
                // The old side of the boundary: the setting of the last
                // move queued, also through several changes before the
                // next move.
                let from = s
                    .advance_change
                    .map_or((g.shaping.advance, g.shaping.smooth_time), |c| c.0);
                let mut old = g.shaping;
                (old.advance, old.smooth_time) = from;
                match g.advance_change_cap(old, next) {
                    ChangeCap::Wait => {}
                    cap => {
                        let limit = match cap {
                            ChangeCap::Limit(q) => Some(q),
                            _ => None,
                        };
                        g.shaping = next;
                        g.toolheads
                            .set_active_advance(next.advance, next.smooth_time);
                        let e_jump = g.advance_junction();
                        s.e_jump = e_jump;
                        s.advance = (next.advance, next.smooth_time);
                        s.advance_change = Some((from, limit));
                        s.shaping_gen += 1;
                        return Ok(());
                    }
                }
            }
        }
        self.wait_idle()?;
        let mut g = lock(&self.inner);
        // Under both locks: nothing queued, nothing running. A move being
        // planned on another thread right now is planned again
        // (`shaping_gen`).
        if g.engine.active() || !self.queue.lock().pending.is_empty() {
            return Err(MachineError::Refused(format!(
                "{what} not changed: motion was queued meanwhile"
            )));
        }
        let mut next = g.shaping;
        change(&mut next)?;
        g.shaping = next;
        g.toolheads
            .set_active_advance(next.advance, next.smooth_time);
        let e_jump = g.advance_junction();
        let mut s = self.queue.lock();
        s.e_jump = e_jump;
        s.advance = (next.advance, next.smooth_time);
        s.advance_change = None;
        s.shaping_gen += 1;
        Ok(())
    }

    /// TEST HOOK (`QueueOptions::capture`): the segments sent in runs
    /// since the last call, as (machine motor index, segment), in order
    /// per motor.
    #[doc(hidden)]
    pub fn take_captured_segments(&self) -> Vec<(usize, kiseki_proto::WireSegment)> {
        std::mem::take(&mut lock(&self.inner).engine.captured)
    }

    /// TEST HOOK (`QueueOptions::capture`): the moves committed since the
    /// last call, in order, with the limits they were queued with and the
    /// profile they run.
    #[doc(hidden)]
    pub fn take_captured_moves(&self) -> Vec<crate::queue::CapturedMove> {
        std::mem::take(&mut lock(&self.inner).engine.captured_moves)
    }

    /// Queue health now (motion queued ahead, per-device buffered time).
    pub fn queue_health(&self) -> crate::QueueHealth {
        let g = lock(&self.inner);
        let now = g.clock().now();
        g.engine.health(now, &self.queue.lock(), self.qopts.horizon)
    }

    /// From now on motion begins only with `more` queued beyond what a start
    /// needs, so that [`crate::QueueHealth::spare`] is about that from its first
    /// moment. As without it, motion begins with less when no move has come for a
    /// moment, or on a flush.
    pub fn begin_motion_with(&self, more: Duration) {
        self.queue.lock().start_with = more;
    }

    /// More motion will be queued, within `within` from now. What is queued and
    /// has not begun ([`crate::QueueHealth::gathering`]) waits that long for it;
    /// begun at once, it would be planned to its stop. A flush or the next move
    /// ends the wait.
    pub fn motion_follows(&self, within: Duration) {
        let mut s = self.queue.lock();
        if !s.idle {
            s.last_push = Some(self.clock().now() + within);
        }
    }

    /// The print-time queue options in force.
    pub fn queue_options(&self) -> QueueOptions {
        self.qopts
    }

    /// Planning and streaming statistics since connect.
    pub fn motion_stats(&self) -> MotionStats {
        lock(&self.inner).engine.stats.clone()
    }

    /// Override the cold-extrusion guard (tests of motion only). Without
    /// one, `allow-cold-extrusion` allows, else the extruder's heater must
    /// read at least its `min-extrude-temp` (simulators without the
    /// extruder's heater allow).
    pub fn set_extrusion_guard(&self, g: Arc<dyn ExtrusionGuard>) {
        lock(&self.inner).guard = Some(g);
    }

    /// The motors moved outside the queue (homing, a single move,
    /// recovery): the queued view is where they stand.
    pub(crate) fn forget_tail(&self) {
        let mut s = self.queue.lock();
        s.tail = None;
        s.last = None;
    }

    /// Run `f` about every `interval` with the devices, in every machine
    /// state, after thermal control (contract in
    /// [`PeriodicTask`](crate::PeriodicTask)).
    pub fn add_periodic(&self, interval: Duration, f: crate::queue::PeriodicTask) {
        lock(&self.inner).periodic.push(crate::queue::Periodic {
            interval,
            last: None,
            f,
        });
    }

    /// Queue `item` unless a fault (or a queue stop) happened since the
    /// fault generation `g0` was read (with the Ready check). `Ok(false)`:
    /// not queued, the shaping settings are no longer those of generation
    /// `sg` under which the item was planned.
    pub(crate) fn push(&self, item: Item, g0: u64, sg: Option<u64>) -> Result<bool, MachineError> {
        self.push_with(item, g0, sg, self.cornering)
    }

    /// Whether the queue takes one more item now: fewer than `cap` items
    /// pending, and the pending motion below [`crate::PENDING_AHEAD`] or
    /// fewer than two items.
    fn has_room(s: &crate::queue::QueueState, cap: usize) -> bool {
        if s.pending.len() >= cap {
            return false;
        }
        // Two items always fit: a long move must not be committed as the
        // last one (planned to rest) while the next waits.
        if s.pending.len() < 2 {
            return true;
        }
        // Time backpressure: keep the motion queued ahead of the devices
        // bounded (pause latency), see `PENDING_AHEAD`.
        let waiting: f64 = s
            .pending
            .iter()
            .map(|i| match i {
                Item::Move(m) => crate::queue::min_duration(m),
                Item::Action(..) | Item::Controls(_) => 0.0,
            })
            .sum();
        waiting < crate::queue::PENDING_AHEAD.as_secs_f64()
    }

    /// Wait at most `wait` until the queue takes one more item (move,
    /// dwell or action) without blocking; queues nothing. `true`: there is
    /// room now, or the next queue call returns at once anyway (a queue
    /// stop to report, the machine not Ready); `false`: still full. A
    /// caller that must look at other things while the planner is full
    /// (the job runner: cancel, pause, console lines) waits here in short
    /// steps instead of inside [`Machine::queue_move`]; with one command
    /// thread, the queue call that follows a `true` does not block for its
    /// first item. Same rule as the blocking wait inside every queue call.
    /// A `true` holds only for one producer: if another thread (a jog
    /// from the API) queues in between, the next queue call blocks as it
    /// would have without this wait (latency only, nothing wrong queued).
    pub fn wait_queue_room(&self, wait: Duration) -> bool {
        let cap = self.qopts.pending.max(1);
        if self.state() != State::Ready {
            return true;
        }
        self.queue
            .wait_timeout(wait, |s| {
                (s.stopped.is_some() || Self::has_room(s, cap)).then_some(())
            })
            .is_some()
    }

    /// [`Machine::push`] with the cornering parameters of the toolhead
    /// limits the move was planned under ([`ToolheadLimits::cornering`]).
    fn push_with(
        &self,
        item: Item,
        g0: u64,
        sg: Option<u64>,
        cornering: Cornering,
    ) -> Result<bool, MachineError> {
        let cap = self.qopts.pending.max(1);
        let mut item = Some(item);
        loop {
            let clk = self.clock.clone();
            let r = self.queue.wait_timeout(Duration::from_millis(100), |s| {
                if let Some(m) = s.stopped.take() {
                    return Some(Err(MachineError::Stopped(m)));
                }
                if s.fault_gen != g0 {
                    return Some(Err(s.gen_error()));
                }
                if sg.is_some_and(|sg| sg != s.shaping_gen) {
                    return Some(Ok(false));
                }
                if !Self::has_room(s, cap) {
                    return None;
                }
                let it = item.take()?;
                if let Item::Move(mut m) = it {
                    let mut cornering = cornering;
                    if let Some((jump, window)) = s.e_jump {
                        cornering.e_jump = jump;
                        cornering.e_window = window;
                    }
                    m.v_junction = crate::queue::junction_for(s.last.as_ref(), &m, &cornering);
                    m.advance = s.advance;
                    m.tag = s.tag;
                    if m.kind == crate::lookahead::Kind::Move {
                        crate::move_log::queued(&self.moves, m.tag);
                    }
                    if let Some((_, Some(cap))) = s.advance_change.take() {
                        // The first move after a change of pressure advance
                        // inside a run, whatever its kind: the epoch
                        // boundary is at its start, and the filament speed
                        // on either side of that junction is limited
                        // (`Machine::set_pressure_advance`).
                        let e = s.last.as_ref().map_or(0.0, |l| l.dir[3].abs());
                        let e = e.max(m.dir[3].abs());
                        if e > 0.0 {
                            m.v_junction = m.v_junction.min(cap / e);
                        }
                    }
                    s.last = Some(m);
                    s.tail = Some(m.end);
                    s.moves_queued += 1;
                    s.pending.push_back(Item::Move(m));
                } else {
                    s.pending.push_back(it);
                }
                s.kicked = true;
                s.idle = false;
                s.last_push = Some(clk.now());
                Some(Ok(true))
            });
            match r {
                Some(Ok(queued)) => {
                    self.queue.notify_all();
                    return Ok(queued);
                }
                Some(Err(e)) => return Err(e),
                None => {
                    let st = self.state();
                    if st != State::Ready {
                        return Err(match st {
                            State::Faulted(r) => MachineError::Faulted(r),
                            s => MachineError::State {
                                op: "queue motion",
                                state: s,
                            },
                        });
                    }
                }
            }
        }
    }

    /// Read every configured endstop now: its electrical level and whether
    /// that counts as triggered (`trigger=`). Use it with the switch open
    /// and pressed to verify the polarity before the first homing. Works
    /// in every state from Connected (no motion).
    pub fn endstops(&self) -> Result<Vec<EndstopStatus>, MachineError> {
        let mut g = lock(&self.inner);
        if matches!(g.state, State::Disconnected | State::Shutdown) {
            return Err(MachineError::State {
                op: "read endstops",
                state: g.state.clone(),
            });
        }
        let mut out = Vec::new();
        for a in Axis::ALL {
            if let Some((es, level, triggered)) = g.endstop_state(a)? {
                out.push(EndstopStatus {
                    axis: a,
                    device: g.cfg.devices[es.device].name.clone(),
                    input: es.name.clone(),
                    pull: es.pull,
                    pull_from_config: es.pull_from_config,
                    external_pull: es.external_pull,
                    floating: g.cfg.axis(a).endstop_floating(),
                    level_high: level,
                    triggered,
                });
            }
        }
        Ok(out)
    }

    /// Home `axes` (empty: X, Y, Z in that order). See `homing`.
    ///
    /// Before any axis of the call moves, each of them with a `homing {
    /// hop }` moves by it, X, Y, Z: a homed axis to here + hop clamped to
    /// its limits, an unhomed one blind by the hop (it stays unhomed; the
    /// default hop of Z: `Inner::blind_hop`). The
    /// hops are planned, and the first axis's homing checked, and
    /// [`Inner::check_before_hop`] run, before the first hop moves.
    ///
    /// Released motors (Configured) are enabled first ([`Machine::enable`],
    /// settle time and alignment included; user decision 2026-12-16,
    /// `docs/decisions.md` "Safety: motors"); every other state is refused
    /// as before. An axis the kinematics cannot home is refused before
    /// the enable. An enable is not a move: if it fails, its error is
    /// returned and the machine is as after a failed `enable`; an abort or
    /// halt raised during the enable ends the call (Faulted) instead of
    /// starting the homing; if the enable succeeds and the homing is then
    /// refused (so nothing moved), the machine stays Ready with the motors
    /// on and every axis unhomed.
    ///
    /// Failure (user decision 2026-12-06, `docs/decisions.md`): once
    /// anything moved, any failure (fault, abort, no trigger, a check
    /// after a move, a refusal of a later axis) leaves **every** axis
    /// unhomed, also an axis this call had just homed and axes it did not
    /// name; the error is then never [`MachineError::Refused`]. A
    /// [`MachineError::Refused`] means nothing moved and nothing changed
    /// (a check of the homing plan can also fail as
    /// [`MachineError::Homing`] before anything moved: see
    /// [`Machine::home_moved`]).
    pub fn home(&self, axes: &[Axis]) -> Result<Vec<crate::HomingReport>, MachineError> {
        self.home_moved(axes, &mut false)
    }

    /// [`Machine::home`] that also tells whether anything moved: `moved`
    /// is set once any motion of this homing started (on success always,
    /// and on every fault, which may cut a move before it reported back).
    /// After a [`MachineError::Refused`] (`moved` false) the homed state
    /// is as it was. Any other error with `moved` still false unhomes the
    /// axis being homed and no other (an endstop that cannot be read or
    /// reads triggered at the far end, an eddy probe reading that is not
    /// plausible or a Z known to be below the approach floor, the eddy
    /// trigger refused at arm or the first step's clock check, the move
    /// to `xy-position` refused: `docs/host-architecture.md` "Homing").
    /// After a hop `moved` is true, so any of these unhomes every axis;
    /// what can be asked before the hops is ([`Inner::check_before_hop`]).
    /// Two rare cases set `moved` although nothing moved (a sensorless
    /// DIAG active at arm, an eddy reading past the range entry height at
    /// arm): on the safe side.
    pub fn home_moved(
        &self,
        axes: &[Axis],
        moved: &mut bool,
    ) -> Result<Vec<crate::HomingReport>, MachineError> {
        // Busy by itself (the idle timeout): it may run with the machine
        // lock free, and a caller need not hold the machine busy.
        let _busy = self.hold_busy();
        *moved = false;
        let axes: Vec<Axis> = if axes.is_empty() {
            Axis::ALL.to_vec()
        } else {
            let mut v = axes.to_vec();
            v.sort();
            v.dedup();
            v
        };
        // The only obstacle is released motors: turn them on (user
        // decision 2026-12-16). Any other state falls through to the
        // refusal below.
        let enabled = self.state() == State::Configured;
        if enabled {
            // What refuses refuses before anything is energised.
            {
                let mut g = lock(&self.inner);
                g.require_free("home")?;
                g.homing_refused(&axes)?;
                if let Some(&first) = axes.first() {
                    g.validate_homing(first)?;
                }
            }
            match self.enable() {
                Ok(()) => {}
                // Faulted from another thread since the look above: the
                // same error as the refusal below.
                Err(MachineError::State {
                    state: State::Faulted(r),
                    ..
                }) => return Err(MachineError::Faulted(r)),
                Err(e) => return Err(e),
            }
        }
        self.wait_idle()?;
        let mut g = lock(&self.inner);
        g.require_ready("home")?;
        if enabled && g.abort.load(Ordering::SeqCst) {
            // The enable and the homing are one operation: an abort (or
            // halt) raised after the enable's last look ends this call as
            // it would have ended the enable, instead of being cleared by
            // the homing's start.
            let reason = g.abort_reason("aborted");
            return Err(g.fault_lost(Lost {
                device: None,
                reason,
            }));
        }
        g.begin_op()?;
        // The hops (`homing { hop }`), Z first (it lifts the nozzle before
        // any X/Y motion), then X, Y: planned, and the first axis's own
        // homing checked, before the first hop moves, so a refusal still
        // means nothing moved.
        let mut hops = g.homing_refused(&axes)?;
        hops.sort_by_key(|h| h.axis != Axis::Z);
        let z_hopped = hops.iter().any(|h| h.axis == Axis::Z);
        if !hops.is_empty()
            && let Some(&first) = axes.first()
        {
            g.validate_homing(first)?;
        }
        let read = if hops.is_empty() {
            None
        } else {
            g.check_before_hop(&axes, z_hopped)?
        };
        let mut out = Vec::new();
        self.forget_tail();
        for hop in &hops {
            let r = match read {
                Some(seen) if hop.axis == Axis::Z => g.eddy_hop(hop, seen, moved),
                _ => g.run_hop(hop, moved),
            };
            if let Err(e) = r {
                if !*moved {
                    return Err(e);
                }
                return Err(g.homing_failed_after_move(hop.axis, e, z_hopped));
            }
        }
        for a in axes {
            match g.home_axis(a, moved) {
                Ok(r) => out.push(r),
                Err(e) if !*moved => return Err(e),
                Err(e) => return Err(g.homing_failed_after_move(a, e, z_hopped)),
            }
        }
        Ok(out)
    }

    /// StallGuard tuning helper (G-code `STALLGUARD_TUNE`, docs/tmc2209.md
    /// "Tuning the threshold"): move sensorless axis `axis` by `distance`
    /// mm (default on a homed axis: half the axis, away from the homing
    /// end; required on an unhomed axis, refused without one; at most the
    /// axis length, inside the limits if the axis is homed) at its homing
    /// speed, with the drivers set up exactly as for its homing (chopper,
    /// homing current; restored on every exit) and DIAG armed as the stop,
    /// reading the DIAG stepper's SG_RESULT during the move. The axis is
    /// unhomed afterwards. Works on a shared driver UART and on socket
    /// lines alike; refused if a motor of the axis is on another device
    /// than the DIAG. Waits for queued motion first;
    /// [`Machine::abort`] stops it (the fault path, as for homing).
    pub fn stall_tune(
        &self,
        axis: Axis,
        distance: Option<f64>,
    ) -> Result<crate::StallTuneReport, MachineError> {
        // Busy by itself (the idle timeout): it may run with the machine
        // lock free, and a caller need not hold the machine busy.
        let _busy = self.hold_busy();
        self.wait_idle()?;
        let mut g = lock(&self.inner);
        g.require_ready("tune StallGuard")?;
        g.begin_op()?;
        g.eddy_probe_refuse_xy("tune StallGuard", axis != Axis::Z)?;
        self.forget_tail();
        g.last_dir = None;
        g.seg_budget.reset();
        g.stall_tune_run(axis, distance)
    }

    /// Quad gantry levelling (`quad-gantry-level` in the config, G-code
    /// `QUAD_GANTRY_LEVEL`): probe near the four corners, move the four Z
    /// motors, repeat until the heights agree, then home Z again. `params`
    /// changes settings for this run. Requirements, refusals and
    /// [`Machine::abort`] as [`Machine::z_tilt_adjust`]. See
    /// `crate::gantry_level`.
    pub fn quad_gantry_level(
        &self,
        params: &crate::GantryLevelParams,
        progress: &mut dyn FnMut(&crate::GantryLevelEvent),
    ) -> Result<crate::GantryLevelReport, MachineError> {
        const WHAT: &str = "level the gantry";
        // As in `z_tilt_adjust`.
        let _busy = self.hold_busy();
        self.refuse_if_moving(WHAT)?;
        let mut g = lock(&self.inner);
        self.refuse_if_moving(WHAT)?;
        g.require_ready(WHAT)?;
        g.eddy_probe_refuse_xy(WHAT, true)?;
        g.begin_op()?;
        self.forget_tail();
        g.last_dir = None;
        g.seg_budget.reset();
        let r = g.gantry_level_run(params, progress);
        r.map_err(|e| g.unhome_left_down(e))
    }

    /// Z tilt levelling (`z-tilt` in the config, G-code `Z_TILT_ADJUST`):
    /// probe the points, correct each Z motor alone, repeat until the
    /// probed heights agree within the tolerance, then home Z again. X, Y
    /// and Z must be homed. Refused while motion is queued (it runs only
    /// at rest: wait for the queue first, as G-code does); [`Machine::abort`]
    /// stops it (the fault path, as for homing). `progress` sees every
    /// probing pass and every correction. See `crate::ztilt`.
    pub fn z_tilt_adjust(
        &self,
        progress: &mut dyn FnMut(&crate::ZTiltEvent),
    ) -> Result<crate::ZTiltReport, MachineError> {
        self.z_tilt_adjust_with(None, progress)
    }

    /// [`Machine::z_tilt_adjust`] with the points measured by `method`
    /// (`None`: what the probe does).
    pub fn z_tilt_adjust_with(
        &self,
        method: Option<crate::ProbeMethod>,
        progress: &mut dyn FnMut(&crate::ZTiltEvent),
    ) -> Result<crate::ZTiltReport, MachineError> {
        // Busy by itself (the idle timeout): it may run with the machine
        // lock free, and a caller need not hold the machine busy.
        let _busy = self.hold_busy();
        self.refuse_if_moving("adjust Z tilt")?;
        let mut g = lock(&self.inner);
        // Again under the machine lock: nothing can have queued motion
        // between the first check and taking it (impl).
        self.refuse_if_moving("adjust Z tilt")?;
        g.require_ready("adjust Z tilt")?;
        g.eddy_probe_refuse_xy("adjust Z tilt", true)?;
        g.begin_op()?;
        self.forget_tail();
        g.last_dir = None;
        g.seg_budget.reset();
        let r = g.z_tilt_run(method, progress);
        r.map_err(|e| g.unhome_left_down(e))
    }

    /// What the eddy travel guard recorded at its last stop
    ///: `None` when the last probing
    /// procedure (`probe.at`, Z tilt, bed mesh) had no guard stop. Cleared
    /// when the next one starts.
    pub fn guard_stop(&self) -> Option<crate::GuardStop> {
        lock(&self.inner).guard_stop.clone()
    }

    /// Measure the bed with the nozzle at X/Y (the Z endstop's probe at
    /// that plus its offset: switch-probe descents or eddy-probe readings
    /// at the scan height), with the `probing` settings: the bed surface Z
    /// there in the frame the last Z homing set ([`crate::PointProbe::z`]:
    /// 0 = the bed at the homing point, + = higher). X, Y, Z homed; refused
    /// while motion is queued, and before any motion when the probe cannot
    /// measure (no probe, eddy probe not working, not calibrated, a
    /// calibration session open). The toolhead ends at the travel height
    /// (`lift` or `scan-height`).
    pub fn probe_point(&self, x: f64, y: f64) -> Result<crate::PointProbe, MachineError> {
        self.probe(&crate::ProbeRequest {
            x: Some(x),
            y: Some(y),
            method: None,
        })
    }

    /// [`Machine::probe_point`] with what may be left out (G-code `PROBE`):
    /// an axis without a value is measured where the nozzle stands, so the
    /// nozzle goes there minus the probe's offset, and a point the probe
    /// cannot reach is refused before anything moves. Such an axis goes back
    /// to where it stood after the measurement, at the travel height; a given
    /// one stays where it was sent. The result is kept in
    /// [`Status::last_probe`]; a failure of any kind, also of the way back,
    /// leaves none.
    pub fn probe(&self, req: &crate::ProbeRequest) -> Result<crate::PointProbe, MachineError> {
        // Busy by itself (the idle timeout): it may run with the machine
        // lock free, and a caller need not hold the machine busy.
        let _busy = self.hold_busy();
        let still = self.refuse_if_moving("probe");
        let mut g = lock(&self.inner);
        g.last_probe = None;
        still?;
        self.refuse_if_moving("probe")?;
        g.require_ready("probe")?;
        g.eddy_probe_refuse_xy("probe", true)?;
        g.begin_op()?;
        self.forget_tail();
        g.last_dir = None;
        g.seg_budget.reset();
        let r = g.probe_run(req).map_err(|e| g.unhome_left_down(e))?;
        g.last_probe = Some(r.clone());
        Ok(r)
    }

    /// Measure the bed mesh (`bed-mesh` in the config, G-code
    /// `BED_MESH_CALIBRATE` / `G29`) and put it in force: every grid point
    /// with the Z probe (switch: probe-at-point descents; eddy: averaged
    /// static readings at the probing scan height, or `method "scan"`),
    /// serpentine order,
    /// with compensation off. X, Y and Z homed; refused while motion is
    /// queued; [`Machine::abort`] stops it (the fault path). On any failure
    /// no mesh is applied and the one in force before (if any) stays.
    /// `progress` sees every point. See `crate::mesh`.
    pub fn bed_mesh_calibrate(
        &self,
        progress: &mut dyn FnMut(&crate::MeshEvent),
    ) -> Result<crate::BedMesh, MachineError> {
        self.bed_mesh_calibrate_area(None, progress)
    }

    /// [`Machine::bed_mesh_calibrate`] over a part of the configured
    /// region: `area` (lower and upper corner, bed X/Y) is turned into a
    /// grid by [`crate::mesh_region`] (clamped to the configured region,
    /// the configured point spacing, at least one cell per axis); `None`
    /// measures the whole configured region. The mesh then covers only
    /// that grid (outside it, the clamped edge values apply).
    pub fn bed_mesh_calibrate_area(
        &self,
        area: Option<crate::MeshArea>,
        progress: &mut dyn FnMut(&crate::MeshEvent),
    ) -> Result<crate::BedMesh, MachineError> {
        self.bed_mesh_calibrate_with(area, None, progress)
    }

    /// [`Machine::bed_mesh_calibrate_area`] measured with `method`
    /// (`None`: the config's). [`crate::MeshMethod::Scan`] reads each row
    /// in one move, with the eddy probe only; `progress` then sees a row's
    /// points when the row is done. [`crate::MeshMethod::Tap`] touches the bed
    /// with the nozzle at every point.
    pub fn bed_mesh_calibrate_with(
        &self,
        area: Option<crate::MeshArea>,
        method: Option<crate::MeshMethod>,
        progress: &mut dyn FnMut(&crate::MeshEvent),
    ) -> Result<crate::BedMesh, MachineError> {
        // Busy by itself (the idle timeout): it may run with the machine
        // lock free, and a caller need not hold the machine busy.
        let _busy = self.hold_busy();
        self.refuse_if_moving("measure the bed mesh")?;
        let mut g = lock(&self.inner);
        self.refuse_if_moving("measure the bed mesh")?;
        g.require_ready("measure the bed mesh")?;
        g.eddy_probe_refuse_xy("measure the bed mesh", true)?;
        g.begin_op()?;
        self.forget_tail();
        g.last_dir = None;
        g.seg_budget.reset();
        let r = g.mesh_calibrate(area, method, progress);
        r.map_err(|e| g.unhome_left_down(e))
    }

    /// The grid [`Machine::bed_mesh_calibrate_area`] would measure for
    /// `area`, including the growth toward the homing point of a switch
    /// probe that cannot reach it; `None` when there is no bed mesh or the
    /// area is refused.
    pub fn bed_mesh_region(&self, area: crate::MeshArea) -> Option<crate::MeshRegion> {
        lock(&self.inner).mesh_run_region(area)
    }

    /// Drop the bed mesh (G-code `BED_MESH_CLEAR`): later moves are not
    /// compensated. Refused while motion is queued (the queued moves were
    /// planned with it). Returns whether there was one.
    pub fn bed_mesh_clear(&self) -> Result<bool, MachineError> {
        self.refuse_if_moving("clear the bed mesh")?;
        let mut g = lock(&self.inner);
        self.refuse_if_moving("clear the bed mesh")?;
        // The motors stay where they are, so the logical Z becomes the
        // motor Z: it must be a legal logical Z.
        if g.comp().is_some() {
            let z = g.toolhead()?[2];
            let zc = g.cfg.axis(Axis::Z).clone();
            if z < zc.min - 1e-9 || z > zc.max + 1e-9 {
                return Err(MachineError::Refused(format!(
                    "clear the bed mesh: the toolhead stands at motor Z{z:.4}, which without the mesh is outside Z position-min {} .. position-max {}: raise Z first (and clear again)",
                    zc.min, zc.max
                )));
            }
        }
        self.forget_tail();
        Ok(g.mesh.take().is_some())
    }

    /// The bed mesh held (applied while X, Y and Z are homed), and whether
    /// it is in force now.
    pub fn bed_mesh(&self) -> Option<(crate::BedMesh, bool)> {
        let g = lock(&self.inner);
        let active = g.comp().is_some();
        g.mesh.clone().map(|m| (m, active))
    }

    /// Install `mesh` as if measured, with the queue idle and the mesh
    /// adding nothing where the toolhead stands (so nothing moves). Test
    /// hook: a fine mesh without probing every point.
    #[doc(hidden)]
    pub fn install_bed_mesh(&self, mesh: crate::BedMesh) -> Result<(), MachineError> {
        self.wait_idle()?;
        let mut g = lock(&self.inner);
        let cur = g.toolhead()?;
        let to = mesh.to_motor(cur);
        if (to[2] - cur[2]).abs() > 1e-9 {
            return Err(MachineError::Refused(
                "the mesh would move the toolhead where it stands".into(),
            ));
        }
        g.mesh = Some(mesh);
        Ok(())
    }

    /// With a bed mesh in force, the toolhead's logical and motor-frame
    /// Z where it stands and the mesh value there (for checking a mesh on
    /// the printer: `motor_z - logical_z == mesh * fade`). Where the motors
    /// stand, so meaningful at rest.
    pub fn mesh_readout(&self) -> Option<crate::MeshReadout> {
        lock(&self.inner).mesh_readout()
    }

    /// Refuse an at-rest operation while the print-time queue has motion.
    pub(crate) fn refuse_if_moving(&self, op: &str) -> Result<(), MachineError> {
        let s = self.queue.lock();
        if s.idle && s.pending.is_empty() {
            Ok(())
        } else {
            Err(MachineError::Refused(format!(
                "{op}: motion is queued or running (a print move); this runs only at rest: wait for the queue first (M400)"
            )))
        }
    }

    /// Probe status with a 100 ms reading (API `eddy.status`, `ks eddy status`).
    pub fn eddy_probe_status(&self) -> Result<crate::EddyProbeStatus, MachineError> {
        self.wait_idle()?;
        let mut g = lock(&self.inner);
        g.begin_op()?;
        g.eddy_probe_status()
    }

    /// Stream the raw readings of load cell `name` (`None`: the only one)
    /// for `seconds` (more than 0, at most
    /// [`crate::load_cell::MAX_READ_S`]) and summarise them: count, rate,
    /// mean, standard deviation, range, drift and failed readings (G-code
    /// `LOAD_CELL_READ`, `docs/load-cell.md`). Waits for queued motion
    /// first. Holds the machine only for each poll (every 5 ms), as the
    /// heat wait does: status, heaters and fans stay live meanwhile. Ends
    /// at once on a fault, a halt (`Faulted`) or an abort (`Refused`).
    /// Refused when the load cell's configuration failed (the reason, e.g.
    /// an image without the reader).
    pub fn load_cell_read(
        &self,
        name: Option<&str>,
        seconds: f64,
    ) -> Result<crate::LoadCellReadReport, MachineError> {
        if !(seconds > 0.0 && seconds <= crate::load_cell::MAX_READ_S) {
            return Err(MachineError::Refused(format!(
                "a load cell read takes more than 0 and at most {} s, not {seconds}",
                crate::load_cell::MAX_READ_S
            )));
        }
        let _busy = self.hold_busy();
        self.wait_idle()?;
        let clk = self.clock.clone();
        let mut run = {
            let mut g = lock(&self.inner);
            g.begin_op()?;
            Self::thermal_state(&g, "read a load cell")?;
            g.load_cell_read_start(name, Duration::from_secs_f64(seconds))?
        };
        let r = loop {
            match lock(&self.inner).load_cell_read_poll(&mut run) {
                Ok(true) => break Ok(()),
                Ok(false) => {}
                Err(e) => break Err(e),
            }
            clk.sleep(Duration::from_millis(5));
        };
        lock(&self.inner).load_cell_read_finish(run, r)
    }

    /// Measure the sample delay of the load cell Z homes through (G-code
    /// `LOAD_CELL_CALIBRATE_DELAY`, `docs/load-cell.md` "Sample delay
    /// calibration"): at the Z homing `xy-position`, `samples` touches at
    /// half the cell's `probe-speed` and as many at `probe-speed`,
    /// alternating, each the fitted contact; the delay error from the two
    /// mean contacts; the corrected delay saved with the machine's data
    /// (`load-cell "<name>" { sample-delay }`) and in force at once (the
    /// cell is configured again). X, Y, Z homed; refused while motion is
    /// queued, before any motion when Z does not home through a load cell,
    /// a speed fails the config's speed check or the saved data cannot be
    /// written; a delay outside 0 to 1 s, or one that would make the
    /// config's speed check refuse `probe-speed`, is not saved. The
    /// toolhead ends at the probing `lift`.
    pub fn load_cell_calibrate_delay(
        &self,
        samples: usize,
    ) -> Result<crate::DelayCalibration, MachineError> {
        let _busy = self.hold_busy();
        self.refuse_if_moving("calibrate the load cell delay")?;
        let mut g = lock(&self.inner);
        self.refuse_if_moving("calibrate the load cell delay")?;
        g.require_ready("calibrate the load cell delay")?;
        g.begin_op()?;
        self.forget_tail();
        g.last_dir = None;
        g.seg_budget.reset();
        g.load_cell_calibrate_delay(samples)
    }

    /// Warnings raised since the last call after bring-up (a load cell
    /// whose configuration failed at a recover, a `SET_TMC_FIELD` TOFF a
    /// recover left in a driver), oldest first.
    pub fn take_warnings(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.inner).late_warnings)
    }

    /// [`Machine::take_warnings`] without waiting for the machine lock:
    /// `None` when it is held (the warnings stay for the next call).
    pub fn try_take_warnings(&self) -> Option<Vec<String>> {
        Some(std::mem::take(&mut self.inner.try_lock()?.late_warnings))
    }

    /// Open a probe calibration session (`ks eddy start`): X and
    /// Y must be homed; the toolhead moves to the eddy probe's calibration X/Y
    /// and Z becomes unhomed. Then [`Machine::force_move`] Z down until
    /// the nozzle touches the bed and [`Machine::eddy_probe_calibrate_accept`].
    pub fn eddy_probe_calibrate_start(&self) -> Result<crate::EddyProbeMeasurement, MachineError> {
        // Busy by itself (the idle timeout): it may run with the machine
        // lock free, and a caller need not hold the machine busy.
        let _busy = self.hold_busy();
        self.wait_idle()?;
        let mut g = lock(&self.inner);
        g.require_ready("calibrate the eddy probe")?;
        g.begin_op()?;
        self.forget_tail();
        g.eddy_probe_cal_begin()
    }

    /// Accept the current position as Z = 0 (the nozzle just grips the
    /// paper), sweep, lift the nozzle to where homing Z by scan ends, fit and
    /// save the calibration in the saved data. Z is left unhomed: home it with the eddy probe next.
    pub fn eddy_probe_calibrate_accept(
        &self,
    ) -> Result<crate::EddyProbeCalibrationReport, MachineError> {
        self.eddy_probe_calibrate_accept_with(&mut |_| {})
    }

    /// [`Machine::eddy_probe_calibrate_accept`] with `progress` called
    /// after every sampled point of the sweep (under the machine lock).
    pub fn eddy_probe_calibrate_accept_with(
        &self,
        progress: &mut dyn FnMut(&crate::SweepEvent),
    ) -> Result<crate::EddyProbeCalibrationReport, MachineError> {
        // Busy by itself (the idle timeout): it may run with the machine
        // lock free, and a caller need not hold the machine busy.
        let _busy = self.hold_busy();
        self.wait_idle()?;
        let mut g = lock(&self.inner);
        g.require_ready("calibrate the eddy probe")?;
        g.begin_op()?;
        self.forget_tail();
        g.eddy_probe_cal_accept(progress)
    }

    /// The eddy probe's calibration session and calibration
    /// from memory (no device read); `None` without an eddy probe. Waits
    /// for the machine lock (a sweep holds it for seconds).
    pub fn eddy_probe_session(&self) -> Option<crate::EddyProbeSessionInfo> {
        lock(&self.inner).eddy_probe_session_info()
    }

    /// [`Machine::eddy_probe_session`] without waiting: `None` when the
    /// machine lock is held (for a publisher that must never wait).
    pub fn try_eddy_probe_session(&self) -> Option<Option<crate::EddyProbeSessionInfo>> {
        Some(self.inner.try_lock()?.eddy_probe_session_info())
    }

    /// Close a calibration session without a result (Z stays unhomed).
    pub fn eddy_probe_calibrate_abort(&self) {
        lock(&self.inner).eddy_probe_cal_abort();
    }

    /// After a fault: clear every device's fault, re-read every motor's
    /// position (re-anchor), and go back to Ready (all motors still
    /// enabled), Configured (released) or Connected (a driver lost its
    /// configuration). Fails, staying faulted, if a link is lost (restart
    /// the machine) or a device does not answer. Homing stays lost.
    ///
    /// Not Faulted: every device is still asked for a latched fault (the
    /// machine may not have seen it yet); if one held a fault the machine
    /// faults and recovers as above, otherwise nothing changes.
    pub fn recover(&self) -> Result<State, MachineError> {
        let mut g = lock(&self.inner);
        // A halt requested and not yet run comes first: no recover now.
        g.recover_halt_point()?;
        if matches!(
            g.state,
            State::Faulted(_) | State::Connected | State::Configured | State::Ready
        ) {
            g.stop_buttons_released()?;
        }
        match g.state {
            State::Faulted(_) => {}
            State::Connected | State::Configured | State::Ready => {
                let mut found = None;
                for i in 0..g.devs.len() {
                    if g.hub.link_failed(i).is_some() {
                        continue;
                    }
                    let dn = g.dname(i);
                    let f = g.devs[i]
                        .client
                        .clear_fault()
                        .map_err(|e| MachineError::Device {
                            device: dn.clone(),
                            source: e,
                        })?;
                    if let Some(f) = f {
                        // Pressed since the check: this recover does not undo
                        // it, whether or not its fault record arrived.
                        if f.code == kiseki_proto::FaultCode::StopInput {
                            let _ = g.devs[i].client.take_stop_pressed();
                            let l = g.button_pressed(i, f.detail);
                            return Err(g.fault_lost(l));
                        }
                        found.get_or_insert(format!(
                            "device `{dn}` fault {:?} ({:?}, {:?})",
                            f.code, f.source, f.severity
                        ));
                    }
                }
                // Pressed behind another fault.
                if let Some(l) = g.stop_pressed() {
                    return Err(g.fault_lost(l));
                }
                match found {
                    Some(reason) => g.fault(reason),
                    None => return Ok(g.state.clone()),
                }
            }
            _ => return Ok(g.state.clone()),
        }
        let gate = self
            .recover_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if gate.is_some_and(|ok| !ok()) {
            return Err(MachineError::RecoverRefused);
        }
        // Nothing queued before the fault survives it (a pending item or a
        // window the motion thread has not dropped yet).
        let q = g.queue.clone();
        let reason = match &g.state {
            State::Faulted(r) => r.clone(),
            s => s.to_string(),
        };
        g.drop_queue(&q, &reason);
        self.forget_tail();
        g.recover()?;
        Ok(g.state.clone())
    }

    /// Halt every device and release every motor; the machine is then
    /// shut down (final). Errors are collected, not fatal: every device is
    /// tried.
    pub fn shutdown(&self) -> Result<(), MachineError> {
        let Some(r) = self.shutdown_report() else {
            return Ok(());
        };
        match r
            .into_iter()
            .find_map(|d| d.release_error.map(|e| (d.device, e)))
        {
            Some((device, source)) => Err(MachineError::Device { device, source }),
            None => Ok(()),
        }
    }

    /// [`Machine::shutdown`], with how every device took it (config
    /// order); `None` when the machine was already shut down (nothing was
    /// sent now, so nothing was confirmed now).
    pub fn shutdown_report(&self) -> Option<Vec<DeviceEnd>> {
        let mut g = lock(&self.inner);
        if g.state == State::Shutdown {
            return None;
        }
        let heat = {
            let Inner {
                peripherals,
                devs,
                hub,
                ..
            } = &mut *g;
            peripherals.all_off_checked(devs, &|i| hub.link_failed(i).is_some())
        };
        g.halt_all(None);
        g.eddy_probe_cal_abort();
        let q = g.queue.clone();
        g.drop_queue(&q, "shut down");
        g.history_fault();
        // Before the release: its event has no position, as the halt may
        // have cut a move.
        g.state = State::Shutdown;
        let released = g.release_each();
        g.motor_fans_idle();
        g.homed = [false; 3];
        self.stop.store(true, Ordering::Relaxed);
        let mut out: Vec<DeviceEnd> = (0..g.devs.len())
            .map(|d| DeviceEnd {
                device: g.dname(d),
                // Read after every send: a link that failed during the
                // shutdown counts as failed.
                link_failed: g.hub.link_failed(d),
                motors: g.motors.iter().filter(|m| m.device == d).count(),
                unconfirmed: Vec::new(),
                release_error: None,
            })
            .collect();
        for (d, heater, why) in heat {
            if let Some(e) = out.get_mut(d) {
                e.unconfirmed
                    .push(format!("heater `{heater}`: zero duty not sent ({why})"));
            }
        }
        for (d, stepper, err) in released {
            if let Some(e) = out.get_mut(d) {
                e.unconfirmed
                    .push(format!("motor `{stepper}`: release not confirmed ({err})"));
                e.release_error.get_or_insert(err);
            }
        }
        Some(out)
    }

    /// Stop whatever operation is running (from another thread, e.g. a
    /// signal handler): its wait loop returns promptly. Motion, homing and
    /// probing (a triggered approach is stopped and disarmed at once) fault
    /// the machine (every device halted, homing lost). A heat wait
    /// (M109/M190, [`Machine::wait_temperature`]) does not fault: the wait
    /// ends, every heater target goes to 0 and the machine stays Ready
    /// (user decision 2026-11-27).
    /// Without an operation running it has no effect: the flag is cleared
    /// when the next operation starts, unless a front end holds it for the
    /// command it has taken ([`Machine::hold_abort`]). Follow with
    /// [`Machine::shutdown`] to release the motors.
    pub fn abort(&self) {
        self.raise_abort();
        self.wake_after_abort();
    }

    /// The first half of [`Machine::abort`]: raise the abort flag only. An
    /// atomic store that takes no lock, so a front end can raise it inside
    /// its own critical section (the daemon does so under the lock it marks
    /// the running command under, so the raise cannot land in the next
    /// command's hold, K-142). Follow with [`Machine::wake_after_abort`]
    /// outside that section.
    pub fn raise_abort(&self) {
        self.abort.store(true, Ordering::SeqCst);
    }

    /// The second half of [`Machine::abort`]: wake the motion thread so a
    /// running operation sees the raised flag at once. Takes the motion
    /// queue lock. A late or extra wake-up is harmless.
    pub fn wake_after_abort(&self) {
        self.queue.lock().kicked = true;
        self.queue.notify_all();
    }

    /// A front end has taken a command that [`Machine::abort`] may end:
    /// the abort flag is cleared now (an earlier abort is not this
    /// command's), and from now until the returned hold is dropped nothing
    /// clears it, not an operation's start either. So an abort raised
    /// between the front end's last look at its own abort mark and the
    /// operation's start ends the operation instead of being lost (K-142),
    /// and every later operation of the same command ends at once too.
    /// Dropping the hold clears the flag (unless a halt is pending), so no
    /// later command inherits it. One hold at a time; call only with no
    /// operation running.
    pub fn hold_abort(&self) -> AbortHold {
        clear_abort(&self.abort, &self.halt_gate);
        self.halt_gate.abort_held.store(true, Ordering::SeqCst);
        AbortHold {
            abort: self.abort.clone(),
            gate: self.halt_gate.clone(),
        }
    }

    /// The machine is busy while the hold lives (the idle timeout,
    /// `machine { idle-timeout }`): a front end holds one for each command
    /// it runs (a temperature wait included) and for a whole job, running
    /// or paused. The machine's own long operations (temperature waits,
    /// heater calibration, homing, probing, ...) hold one themselves. The
    /// idle clock starts when the last hold is dropped and the queued
    /// motion has run out. Status reads need none.
    pub fn hold_busy(&self) -> crate::BusyHold {
        crate::BusyHold::new(&self.activity)
    }

    /// Whether the abort flag is raised now (for checks and tests).
    pub fn abort_raised(&self) -> bool {
        self.abort.load(Ordering::SeqCst)
    }

    /// Clear the abort flag at the end of the command an abort was meant
    /// for, so that no later operation can inherit it (a front end that
    /// raised the flag again after a line, `ks-printer`'s console).
    /// Never clears it while a halt is pending (as every clear). Call only
    /// with no operation running.
    pub fn clear_abort_after_command(&self) {
        clear_abort(&self.abort, &self.halt_gate);
    }

    /// Emergency halt (a signal outside a job): every heater off, every
    /// device halted, the machine Faulted with `reason`; the motors stay
    /// enabled (no release: user decision 2026-11-27; the devices'
    /// host-loss timeout releases them once the host is gone).
    ///
    /// Never starved: the halt-pending marker ([`HaltGate`]) is raised
    /// before the abort flag, so no operation can start (or clear the
    /// flag) until the halt has run, and the lock is taken ahead of every
    /// other caller ([`Lock::lock_urgent`]). The halt runs as soon as the
    /// operation holding the lock (if any) has ended on the abort flag.
    /// The marker is lowered by a guard, so a panic while the fault is
    /// applied cannot leave it raised.
    ///
    /// Precondition: never call it from code that already holds the
    /// machine lock (a z-tilt or mesh progress callback, the recover gate):
    /// it would wait for itself, and while it waits every other locker
    /// waits too.
    pub fn halt(&self, reason: &str) {
        self.halt_gate.raise(reason);
        let _pending = HaltPendingHold(self.halt_gate.clone());
        self.abort();
        let mut g = self.inner.lock_urgent();
        g.fault(reason.to_string());
        // The lock is released before the marker is lowered (drop order:
        // `g` first, then `_pending`).
    }

    /// An emergency stop asked for by G-code (`M112` in a file, a macro or
    /// a batch): the owner is told ([`Machine::set_stop_notice`]), then
    /// [`Machine::halt`], with its precondition.
    pub fn emergency_stop(&self, reason: &str) {
        self.stop_notice.tell(StopBy::Gcode);
        self.halt(reason);
    }

    /// The longest time any caller has held the machine lock since the
    /// machine started (on the machine's clock), and the source location
    /// that took it. A [`Machine::halt`] waits at most this long for the
    /// lock (plus the halt's own work), so it is the measured part of the
    /// emergency-stop bound.
    pub fn longest_lock_hold(&self) -> (Duration, Option<String>) {
        let (d, at) = self.inner.longest_hold();
        (d, at.map(|l| format!("{}:{}", l.file(), l.line())))
    }

    /// The motor-frame direction of the last move queued (the corner
    /// check of the next move's segment-density estimate reads it). Test
    /// hook, not for production: a refused queued move must leave it as
    /// it was.
    #[doc(hidden)]
    pub fn last_queued_dir(&self) -> Option<[f64; 4]> {
        lock(&self.inner).last_dir
    }

    /// Per motor the learned segments per move in each class (from rest,
    /// cornered, smooth) and over all moves, the segment budget's
    /// predicted costs. Test hook.
    #[doc(hidden)]
    pub fn seg_densities(&self) -> Vec<[f64; crate::seg_budget::N_CLASSES + 1]> {
        lock(&self.inner).seg_density.clone()
    }

    /// What triggered moves left behind: per device the stop-group
    /// armings it holds (`kiseki/group/list`; `None` when the read failed),
    /// and the relay routes installed in the hub. Both are empty after any
    /// triggered move ended, refused or not (tests check it). Test hook,
    /// not for production: it holds the machine lock across a round trip
    /// to every device.
    #[doc(hidden)]
    pub fn leftover_stop_state(&self) -> (Vec<Option<usize>>, usize) {
        let mut g = lock(&self.inner);
        let armed = g
            .devs
            .iter_mut()
            .map(|d| {
                d.client
                    .request::<kiseki_proto::GroupListEp>(&())
                    .ok()
                    .map(|l| l.armings.iter().flatten().count())
            })
            .collect();
        (armed, g.hub.route_count())
    }

    /// Per relay thread: whether its real-time priority request succeeded
    /// (empty when none was requested).
    pub fn rt_status(&self) -> kiseki_host::relay::RtStatus {
        lock(&self.inner).hub.rt_status()
    }

    /// TEST HOOK, not part of the machine API: raise the halt-pending
    /// marker as [`Machine::halt`] does before it takes the lock, without
    /// the halt itself; lowered when the guard drops. Models the instant
    /// between a halt's request and its run.
    #[doc(hidden)]
    pub fn hold_halt_pending(&self, reason: &str) -> HaltPendingHold {
        self.halt_gate.raise(reason);
        HaltPendingHold(self.halt_gate.clone())
    }

    /// The reason of a halt requested and not yet run ([`Machine::halt`]
    /// between its request and the moment it has the machine lock).
    pub fn halt_pending(&self) -> Option<String> {
        self.halt_gate.pending()
    }

    /// TEST AND DIAGNOSTIC HOOK: re-read which drivers the devices report
    /// energised and bring the motor fans' view in line (done once at
    /// connect; a test that enables drivers behind the machine's back, as
    /// a host restart would find them, calls it to model that).
    #[doc(hidden)]
    pub fn resync_motor_state(&self) {
        lock(&self.inner).seed_motor_state();
    }

    /// TEST AND DIAGNOSTIC HOOK, not part of the machine API: run `f` with
    /// the raw device clients and the hub while the machine is locked.
    /// Anything sent here bypasses the state machine and position tracking.
    #[doc(hidden)]
    pub fn with_devices<R>(&self, f: impl FnOnce(&mut [Device<HubLink>], &Hub) -> R) -> R {
        let mut g = lock(&self.inner);
        let Inner { devs, hub, .. } = &mut *g;
        f(devs, hub)
    }
}

impl Drop for Machine {
    /// Stops the service thread, then best effort and bounded in time
    /// (200 ms per request): halt every device and release every motor.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.queue.lock().stop = true;
        self.queue.notify_all();
        if let Some(h) = self.motion.take() {
            let _ = h.join();
        }
        if let Some(h) = self.service.take() {
            let _ = h.join();
        }
        let mut g = lock(&self.inner);
        if g.state != State::Shutdown {
            for d in g.devs.iter_mut() {
                d.client.timeout = Duration::from_millis(200);
            }
            g.heaters_off();
            g.halt_all(None);
            let _ = g.release_all();
            g.motor_fans_idle();
            g.state = State::Shutdown;
        }
    }
}

/// The devices a bring-up has started (sent anything beyond identify),
/// in config order, before the machine exists. Made safe by
/// [`Started::make_safe`] when the bring-up fails, and by `Drop` (errors
/// ignored) when it panics; emptied when the machine takes them.
struct Started {
    devs: Vec<Device<HubLink>>,
    names: Vec<String>,
}

impl Started {
    /// Best effort, every started device: halt, every heater off, every
    /// motor released, with a 200 ms limit per request; a device that
    /// does not answer the halt is skipped (its host-loss timeout, never
    /// changed by this bring-up, is the backstop). Returns what failed.
    fn make_safe(&mut self) -> Vec<String> {
        let mut errs = Vec::new();
        for (dev, name) in self.devs.iter_mut().zip(&self.names) {
            let caps = dev.info.caps;
            let c = &mut dev.client;
            c.timeout = Duration::from_millis(200);
            if let Err(e) = c.halt() {
                errs.push(format!("device `{name}`: halt: {e}; skipped"));
                continue;
            }
            match c.thermal_info() {
                Ok(t) => {
                    for h in 0..t.heaters {
                        if let Err(e) = c.set_heater(h, 0, 0) {
                            errs.push(format!("device `{name}`: heater {h} off: {e}"));
                        }
                    }
                }
                // An image that does not know the request has no heater.
                Err(HostError::Wire(WireError::UnknownKey)) => {}
                Err(e) => errs.push(format!("device `{name}`: thermal info: {e}")),
            }
            for m in 0..caps.motors {
                if m < 8 && caps.unavailable_motors & (1 << m) != 0 {
                    continue;
                }
                if let Err(e) = c.enable_motor(m, false) {
                    let gone = matches!(e, HostError::Timeout(_) | HostError::Link(_));
                    errs.push(format!("device `{name}`: release motor {m}: {e}"));
                    if gone {
                        break;
                    }
                }
            }
        }
        self.devs.clear();
        errs
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        if !self.devs.is_empty() {
            let _ = self.make_safe();
        }
    }
}

/// Set the device's host-loss timeout from the config and check the
/// device's answer.
fn apply_host_timeout(dev: &mut Device<HubLink>, d: &DeviceConfig) -> Result<(), MachineError> {
    let want = match d.host_loss_timeout {
        HostLossTimeout::Off => HostTimeout::Off,
        HostLossTimeout::Millis(ms) => HostTimeout::Millis(ms),
    };
    let got = dev
        .client
        .host_timeout(Some(want))
        .map_err(|e| MachineError::Device {
            device: d.name.clone(),
            source: e,
        })?;
    if got != want {
        return Err(MachineError::Device {
            device: d.name.clone(),
            source: HostError::Protocol(format!(
                "host-loss timeout set to {want:?}, device reports {got:?}"
            )),
        });
    }
    Ok(())
}

/// Background service: keeps every clock model fresh, notices device
/// faults and failed links while the machine is idle (an operation in
/// progress holds the lock and services the devices itself).
fn service_loop(inner: &Lock<Inner>, stop: &AtomicBool, health: &crate::health::Health) {
    // Any end of this thread stops heater duty (`Health::check`).
    let _exit = crate::health::ExitFlag(&health.service_dead);
    // Never block on the machine lock in this thread (its heartbeat).
    let clock = health.clock().clone();
    while !stop.load(Ordering::Relaxed) {
        health.service_beat();
        // Every 20 ms, or exactly at a pending faulted release. The wait is
        // computed from the last service pass (under its lock), so a busy
        // lock can never make the loop spin without sleeping.
        let mut wait = Duration::from_millis(20);
        if let Some(mut g) = inner.try_lock() {
            // A streaming run services its devices itself (it reads their
            // acks and credit).
            let r = crate::health::catch(|| {
                if !g.engine.running()
                    && let Err(l) = g.service(&[])
                {
                    g.fault_lost(l);
                }
            });
            if let Err(p) = r {
                // A bug in a service pass (thermal, a periodic task, the
                // supervision): fault, heaters off first.
                g.fault(format!("service thread {p}"));
            }
            // The idle timeout: only here, with no operation holding the
            // lock (`crate::idle`).
            if let Err(p) = crate::health::catch(|| g.idle_check()) {
                g.fault(format!("service thread {p}"));
            }
            for at in [g.release_at(), g.idle_at()].into_iter().flatten() {
                wait = wait.min(at.saturating_duration_since(clock.now()));
            }
        }
        // At least 1 us: progress in virtual time even at a deadline that
        // the pass above did not reach yet.
        clock.sleep(wait.max(Duration::from_micros(1)));
    }
}

/// See [`kiseki_config::STALL_ENABLE_FRACTION`].
pub(crate) use kiseki_config::STALL_ENABLE_FRACTION;

/// The TMC2209 settings of stepper `si` (`None` without a register bus):
/// the config's values, with `chopper` overriding the driver mode and
/// `run_current` the run current (the hold current follows as the same
/// fraction; a sensorless homing's `current=`), and StallGuard (SGTHRS,
/// TCOOLTHRS) when an axis homes on its DIAG.
pub(crate) fn driver_settings(
    cfg: &PrinterConfig,
    kin: &Kinematics,
    si: usize,
    chopper: Option<kiseki_config::Chopper>,
    run_current: Option<f64>,
) -> Option<kiseki_host::tmc2209::Settings> {
    use kiseki_host::tmc2209;
    let s = cfg.steppers.get(si)?;
    let d = s.driver.as_ref()?;
    let stall = cfg.axes.iter().find_map(|a| {
        let st = a.stall.as_ref().filter(|st| st.stepper == si)?;
        let h = a.homing.as_ref()?;
        // The motor's exact share of the homing move: its constant share
        // along the homing axis (the row entry's magnitude for the linear
        // kinematics), as config load's StallGuard speed check takes it.
        // Not `worst_axis_share`: an upper bound over the workspace, and
        // a share stated too large puts the threshold above the homing
        // speed and turns stall detection off (K-593 review finding 3).
        // Without a constant share (refused at config load for a stall
        // stepper; only a kinematics installed past validation gets here)
        // there is no exact share to take: TCOOLTHRS 0 keeps DIAG off.
        // Bring-up records it (`Inner::stall_detect` clear), and
        // sensorless homing and `STALLGUARD_TUNE` of the axis are refused
        // on that record before anything is switched or moves, whatever
        // the kinematics answers later (`Inner::stall_detection_on`).
        let tcoolthrs = match kin.const_share(si, a.axis) {
            Some(share) => tmc2209::tstep(
                STALL_ENABLE_FRACTION * h.speed * share.abs() / s.rotation_distance,
                s.full_steps,
            ),
            None => 0,
        };
        Some(tmc2209::Stall {
            sgthrs: st.threshold,
            tcoolthrs,
        })
    });
    let run_current = run_current.unwrap_or(d.run_current);
    Some(tmc2209::Settings {
        sense_ohm: d.sense_ohm,
        run_current,
        hold_fraction: d.hold_fraction,
        microsteps: s.microsteps,
        interpolate: d.interpolate,
        chopper: match chopper.unwrap_or(d.chopper) {
            kiseki_config::Chopper::StealthChop => tmc2209::Chopper::StealthChop,
            kiseki_config::Chopper::SpreadCycle => tmc2209::Chopper::SpreadCycle,
        },
        // TPWMTHRS (docs/tmc2209.md "Sensorless homing"): 0 whenever a stall
        // stepper runs StealthChop (bring-up of a StealthChop stepper, the
        // homing switch of a SpreadCycle one); the OTP default back on the
        // restore to SpreadCycle; untouched otherwise. A host crash during
        // a homing switch leaves TPWMTHRS = 0 on a SpreadCycle stepper:
        // harmless, the register only matters with StealthChop and
        // `en_spreadcycle` (GCONF) is written again at the next bring-up;
        // the next homing switch writes it afresh.
        tpwmthrs: match (&stall, chopper.unwrap_or(d.chopper), chopper) {
            (None, ..) => None,
            (Some(_), kiseki_config::Chopper::StealthChop, _) => Some(tmc2209::Tpwmthrs::Zero),
            (Some(_), kiseki_config::Chopper::SpreadCycle, Some(_)) => {
                Some(tmc2209::Tpwmthrs::OtpDefault)
            }
            (Some(_), kiseki_config::Chopper::SpreadCycle, None) => None,
        },
        stall,
        ..tmc2209::Settings::new(d.sense_ohm, run_current)
    })
}

/// The wire kind of a configured driver chip.
fn wire_kind(k: kiseki_config::ModuleKind) -> DriverKind {
    match k {
        kiseki_config::ModuleKind::Tmc5160 => DriverKind::Tmc5160,
        _ => DriverKind::Tmc2209,
    }
}

/// Bring-up check: every axis's configured velocity must be reachable
/// within each moving motor's device step limit.
fn check_step_rates(
    cfg: &PrinterConfig,
    kin: &Kinematics,
    devs: &[Device<HubLink>],
    motors: &[Motor],
    limits: &[u8],
) -> Result<(), MachineError> {
    for ax in Axis::ALL {
        let ac = cfg.axis(ax);
        let v = ac.max_velocity.min(cfg.kinematics.max_velocity);
        for (i, m) in motors.iter().enumerate() {
            // The worst share over the workspace (the row entry's
            // magnitude for the linear kinematics).
            let share = kin.worst_axis_share(i, ax);
            if share == 0.0 {
                continue;
            }
            let d = &devs[m.device];
            // The fitted clock rate (a simulator may run slower than nominal).
            let f = d.clock.rate.max(1.0) / f64::from(d.info.caps.motion_tick_ticks.max(1));
            let limit = step_cap(limits[m.device]) * f;
            let need = v * m.spm * share;
            if need > limit {
                return Err(MachineError::StepRate {
                    stepper: m.stepper.clone(),
                    device: cfg.devices[m.device].name.clone(),
                    axis: ax,
                    need,
                    limit,
                    max_velocity: limit / (m.spm * share),
                });
            }
        }
    }
    Ok(())
}

/// Microsteps per motion tick the planner uses for a device limit: a margin
/// below it (a fractional position can add one step in a sample), and
/// below the wire's 127.
pub(crate) fn step_cap(max_steps_per_tick: u8) -> f64 {
    (f64::from(max_steps_per_tick) - 0.05).clamp(0.5, 120.0)
}

/// The planner's margin below [`step_cap`]: wire rounding and the
/// clock-rate estimate.
pub(crate) const STEP_MARGIN: f64 = 0.995;

/// What a change of pressure advance inside a run needs at its boundary
/// ([`Inner::advance_change_cap`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum ChangeCap {
    /// No limit: the advance does not change.
    Free,
    /// The filament speed, mm/s, allowed on either side of the junction.
    Limit(f64),
    /// No junction speed holds the limits: wait for the queue instead.
    Wait,
}

/// Extruder limits under pressure advance ([`Inner::advance_limits`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AdvanceLimits {
    /// Filament speed limit of moves with X/Y/Z motion, mm/s
    /// (`max-velocity` and the step rate).
    pub e_lim: f64,
    /// Filament speed limit of extrude-only moves, mm/s.
    pub only_lim: f64,
    /// Largest filament acceleration `r a` of an advanced move, mm/s^2.
    pub rate: f64,
    /// Filament speed step allowed at a junction, mm/s.
    pub jump: f64,
    /// Bound on the advance term of the extruder's speed, mm/s.
    pub reserve: f64,
    /// The same next to a stop (extrude-only moves), mm/s.
    pub reserve_only: f64,
    /// Bound on the advance term of the extruder's acceleration outside
    /// advanced moves, mm/s^2.
    pub accel_reserve: f64,
}

/// The limits planning applies because of the shaping settings in force
/// ([`Machine::shaped_limits`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShapedLimits {
    /// Per-axis velocity caps X, Y, Z, mm/s, for motors that mix axes
    /// under different shapers (infinite: no cap).
    pub axis_velocity: [f64; 3],
    /// Per-axis acceleration caps likewise, mm/s^2.
    pub axis_accel: [f64; 3],
    /// Extruder limits under pressure advance.
    pub advance: Option<AdvanceLimits>,
}

/// The refusal of a move to `p` the kinematics cannot reach: nothing was
/// sent (every caller maps the target before queueing or sending).
pub(crate) fn unreachable_refusal(p: [f64; 3], e: &Unreachable) -> MachineError {
    MachineError::Refused(format!("X{} Y{} Z{}: {e}", p[0], p[1], p[2]))
}

/// The refusal of a straight move `from` -> `to` that leaves the
/// kinematics' workspace on the way ([`KinematicsModel::check_move`]):
/// nothing was queued.
pub(crate) fn unreachable_line_refusal(
    from: [f64; 3],
    to: [f64; 3],
    e: &Unreachable,
) -> MachineError {
    MachineError::Refused(format!(
        "move X{} Y{} Z{} -> X{} Y{} Z{}: {e}",
        from[0], from[1], from[2], to[0], to[1], to[2]
    ))
}

/// The linear map the exact-segment path runs on (`MotorMap` per motor,
/// the shaping step-rate proof, the resonance excitation), taken once at
/// bring-up: refused (`kinematics::NEEDS_FITTED_SEGMENTS`) for a
/// kinematics without one, before any device is configured or energised.
/// A loaded config never reaches the refusal: validation runs the same
/// check (`kinematics::exact_map`).
pub(crate) fn exact_map(kin: &Kinematics) -> Result<&LinearMap, MachineError> {
    crate::kinematics::exact_map(kin).map_err(MachineError::Refused)
}

/// Seconds to a Duration, saturating (never panics).
pub(crate) fn secs(s: f64) -> Duration {
    Duration::try_from_secs_f64(s.max(0.0)).unwrap_or(Duration::from_secs(u32::MAX.into()))
}

/// One motor's stream in a move.
struct Stream {
    motor: usize,
    segs: Vec<WireSegment>,
    mirror: Mirror,
    start_tick: Tick,
    ticks: u64,
    /// Next segment to send.
    next: usize,
    /// Free device queue slots as last reported.
    free: usize,
    depth: usize,
    last_probe: Instant,
}

/// A move checked and planned, nothing sent yet.
struct Prepared {
    devs: Vec<usize>,
    streams: Vec<Stream>,
    bound: f64,
}

impl Inner {
    /// The active toolhead (`crate::toolhead`), if the config has one.
    pub(crate) fn active_toolhead(&self) -> Option<&kiseki_config::ToolheadConfig> {
        self.toolheads.active_of(&self.cfg)
    }

    /// The active toolhead's extruder: the E axis's limits and checks.
    pub(crate) fn active_extruder(&self) -> Option<&kiseki_config::ExtruderConfig> {
        self.active_toolhead().and_then(|t| t.extruder.as_ref())
    }

    /// The active toolhead's heater: the one the cold-extrusion guard
    /// reads.
    pub(crate) fn active_heater(&self) -> Option<&str> {
        self.active_toolhead().and_then(|t| t.heater.as_deref())
    }

    /// The machine's time source (its hub's, i.e. its links').
    pub(crate) fn clock(&self) -> Clock {
        self.hub.clock()
    }

    /// Whether an open accelerometer stream leaves room for `op`. A stop
    /// is always allowed. What arms a trigger, or holds the sensors' and
    /// drivers' buses, is not.
    fn stream_allows(&self, op: &str) -> bool {
        match self.streaming {
            None => true,
            Some(_) if op == "stop motion" => true,
            Some(t) => {
                matches!(op, "move" | "dwell" | "queue an action")
                    && t == std::thread::current().id()
            }
        }
    }

    /// Whether nothing under way refuses `op`, whatever the state.
    fn require_free(&self, op: &str) -> Result<(), MachineError> {
        let why = if self.measuring {
            "a resonance measurement is running (it ends by itself; machine.abort stops it)"
        } else if self.recording {
            "an accelerometer recording is running (it runs at rest; machine.abort ends it)"
        } else if !self.stream_allows(op) {
            "an accelerometer stream is open, which allows only plain moves of its session (close the stream first)"
        } else {
            return Ok(());
        };
        Err(MachineError::Refused(format!("{op}: {why}")))
    }

    pub(crate) fn require_ready(&self, op: &'static str) -> Result<(), MachineError> {
        match &self.state {
            State::Ready => self.require_free(op),
            State::Faulted(r) => Err(MachineError::Faulted(r.clone())),
            s => Err(MachineError::State {
                op,
                state: s.clone(),
            }),
        }
    }

    /// An operation starts: an abort requested while idle is dropped,
    /// but a halt requested and not yet run is not ([`HaltGate`]): the
    /// operation is refused and the machine faults with the halt's reason
    /// at once (heaters off, every device halted), before anything moves.
    pub(crate) fn begin_op(&mut self) -> Result<(), MachineError> {
        // An operation is activity: the idle clock restarts after it.
        self.activity.touch();
        // Before it changes anything.
        self.note_history();
        self.clear_abort();
        if let Some(reason) = self.halt_gate.pending() {
            return Err(self.fault_lost(Lost {
                device: None,
                reason,
            }));
        }
        Ok(())
    }

    /// Clear the abort flag, unless a halt is pending: then it stays
    /// raised. Every clear of the flag goes through here. (SeqCst: either
    /// this sees the halt's raised marker, or the halt's later store of the
    /// flag comes after this clear.)
    pub(crate) fn clear_abort(&self) {
        clear_abort(&self.abort, &self.halt_gate);
    }

    /// The fault reason for an operation ended by the abort flag: the
    /// pending halt's reason if there is one, else `what`.
    pub(crate) fn abort_reason(&self, what: impl Into<String>) -> String {
        self.halt_gate.pending().unwrap_or_else(|| what.into())
    }

    pub(crate) fn dname(&self, d: usize) -> String {
        self.cfg.devices[d].name.clone()
    }

    /// Toolhead from the motors' whole microsteps (every axis, homed or
    /// not; internal).
    /// [`MachineError::NoPosition`] when the kinematics has no toolhead
    /// position for the motors (never for the linear kinematics).
    pub(crate) fn toolhead(&self) -> Result<[f64; 3], MachineError> {
        let mm: Vec<f64> = self.motors.iter().map(Motor::mm).collect();
        self.toolhead_of(&mm)
    }

    /// Toolhead from motor travel `mm` (one per motor, config order);
    /// [`MachineError::NoPosition`] when the kinematics has none there.
    pub(crate) fn toolhead_of(&self, mm: &[f64]) -> Result<[f64; 3], MachineError> {
        self.kin
            .toolhead_from_motors(mm)
            .ok_or(MachineError::NoPosition)
    }

    /// Motor travel (mm, one per motor) for the toolhead at `p`, refused
    /// ([`unreachable_refusal`]) where the kinematics cannot reach it.
    /// `near`: the motors' current travel, for a kinematics with branches.
    pub(crate) fn motors_for(
        &self,
        p: [f64; 3],
        near: Option<&[f64]>,
    ) -> Result<Vec<f64>, MachineError> {
        self.kin
            .motors_from_toolhead(p, near)
            .map_err(|e| unreachable_refusal(p, &e))
    }

    /// The straight move `from` -> `to` (motor frame) refused
    /// ([`unreachable_line_refusal`]) where it leaves the kinematics'
    /// workspace on the way ([`KinematicsModel::check_move`], after the
    /// configured box check). Always `Ok` for the linear kinematics.
    pub(crate) fn check_line(&self, from: [f64; 3], to: [f64; 3]) -> Result<(), MachineError> {
        self.kin
            .check_move(from, to)
            .map_err(|e| unreachable_line_refusal(from, to, &e))
    }

    /// Where the motors stand, mm of travel each (config order).
    pub(crate) fn motor_mm(&self) -> Vec<f64> {
        self.motors.iter().map(Motor::mm).collect()
    }

    /// Toolhead and extruder (filament mm) from the motors' whole
    /// microsteps.
    pub(crate) fn pose(&self) -> Result<[f64; 4], MachineError> {
        let t = self.toolhead()?;
        let e = self
            .motors
            .iter()
            .find(|m| m.e != 0.0)
            .map_or(0.0, Motor::mm);
        Ok([t[0], t[1], t[2], e])
    }

    /// The queued view: the end of everything queued, else where the motors
    /// stand.
    pub(crate) fn queued_pose(&self) -> Result<[f64; 4], MachineError> {
        let tail = self.queue.lock().tail;
        tail.map_or_else(|| self.pose(), Ok)
    }

    /// Motion ticks per second of device `d` (fitted clock rate).
    pub(crate) fn tick_rate(&self, d: usize) -> f64 {
        let d = &self.devs[d];
        d.clock.rate.max(1.0) / f64::from(d.info.caps.motion_tick_ticks.max(1))
    }

    /// Per-axis velocity and acceleration caps (mm/s, mm/s^2 for X, Y, Z;
    /// infinite: none) that keep every motor mixing axes under **different
    /// impulse sets** (CoreXY belts with different X and Y shapers) within
    /// its step rate and its `max-accel`; `None` when no motor does.
    ///
    /// Proof (`docs/host-architecture.md`, "Limits: the proofs"): a shaped
    /// axis velocity is `Σ A_i v(t - d_i)` with `A_i > 0`, `Σ A_i = 1`, a
    /// weighted mean of that axis' planned velocity at several times. When
    /// all of a motor's axes share one impulse set, the motor's shaped rate
    /// is the same mean of its planned rate, which every move keeps below
    /// the cap. When they differ, the means are taken at different times,
    /// possibly in different moves, and only
    /// `|rate| <= Σ_j |c_j| max|v_j|` holds, the maxima over all moves.
    /// Every move is planned within the axis caps `V_j` returned here
    /// (`v |u_j| <= V_j`), chosen as the configured axis limits scaled so
    /// that `Σ_j |c_j| V_j` is at most the motor's step-rate limit. The
    /// same argument with accelerations gives the acceleration caps for a
    /// motor with a `max-accel`.
    pub(crate) fn mixed_axis_caps(&self) -> Option<([f64; 3], [f64; 3])> {
        let sh = &self.shaping;
        if sh.x == sh.y {
            return None;
        }
        // The impulse set of each axis (Z: none).
        let set = [sh.x, sh.y, None];
        let k = &self.cfg.kinematics;
        let lim_v = Axis::ALL.map(|ax| k.max_velocity.min(self.cfg.axis(ax).max_velocity));
        let lim_a = Axis::ALL.map(|ax| k.max_accel.min(self.cfg.axis(ax).max_accel));
        let (mut sv, mut sa) = (1.0f64, 1.0f64);
        let mut any = false;
        let mut used = [false; 3];
        for i in 0..self.motors.len() {
            let map = self.motor_map(i);
            let on: Vec<usize> = (0..3).filter(|&j| map.c[j] != 0.0).collect();
            if on.iter().all(|&j| set[j] == set[on[0]]) {
                continue;
            }
            any = true;
            for &j in &on {
                used[j] = true;
            }
            let cap = STEP_MARGIN
                * step_cap(self.step_limit(self.motors[i].device))
                * self.tick_rate(self.motors[i].device)
                - self.offsets[i].rate_reserve();
            let need: f64 = on.iter().map(|&j| map.c[j].abs() * lim_v[j]).sum();
            if need > cap {
                sv = sv.min(cap / need);
            }
            if let Some(ma) = self.cfg.steppers[i].max_accel {
                let r = self.lin.row(i);
                let need: f64 = on.iter().map(|&j| r[j].abs() * lim_a[j]).sum();
                if need > ma {
                    sa = sa.min(ma / need);
                }
            }
        }
        any.then(|| {
            let cap = |lim: [f64; 3], s: f64| {
                [0, 1, 2].map(|j| if used[j] { lim[j] * s } else { f64::INFINITY })
            };
            (cap(lim_v, sv), cap(lim_a, sa))
        })
    }

    /// The extruder limits under pressure advance; `None` when it is off.
    ///
    /// With `q(t)` the planned speed of the advanced filament (0 outside
    /// advanced moves) and `p(t)` that of the other filament motion, the
    /// extruder runs at `p + q + (K/w) (q(t + w/2) - q(t - w/2))`
    /// (`crate::shaping`). The last term, the *advance term*, is bounded
    /// through how much `q` can change in a time span `τ`:
    ///
    /// * inside moves at most `rate τ`: every advanced move accelerates at
    ///   `rate / r` at most (`r` its filament per mm of path);
    /// * at junctions at most `jump (τ / w + 1)`
    ///   ([`Cornering::e_window`]); `q` is 0 on both sides of a stop.
    ///
    /// Over the window (`τ = w`) the advance term is within
    /// `reserve = K rate + 2 (K/w) jump`; next to a stop (an extrude-only
    /// move starts and ends at rest; `τ = w/2`) within
    /// `reserve_only = K rate / 2 + 1.5 (K/w) jump`. Every move that turns
    /// the extruder is planned that much below its limit, so the limits
    /// hold on the wire for any path. Its acceleration: `rate (1 + 2 K/w)`
    /// in an advanced move, the move's own plus `accel_reserve =
    /// 2 (K/w) rate` in any other. `rate` is the least of: both extruder
    /// accelerations over `1 + 2 K/w`; half the lowest velocity limit over
    /// `K` (the advance term of the acceleration takes at most half of
    /// it); and the filament acceleration of a line with a cross-section
    /// of `nozzle-diameter^2` at the toolhead's `max-accel` (a thicker
    /// line accelerates more slowly while advance is on). `jump` is the
    /// configured `instantaneous-velocity` over `max(1, K/w)`, and at most
    /// an eighth of the lowest velocity limit over `K/w`.
    pub(crate) fn advance_limits(&self) -> Option<AdvanceLimits> {
        self.advance_limits_for(&self.shaping)
    }

    /// [`Inner::advance_limits`] under the settings `sh`.
    pub(crate) fn advance_limits_for(&self, sh: &crate::Shaping) -> Option<AdvanceLimits> {
        let x = self.active_extruder()?;
        if !sh.advancing() {
            return None;
        }
        let (k, g) = (sh.advance, sh.advance_gain());
        let mut step = f64::INFINITY;
        for i in 0..self.motors.len() {
            let c3 = self.motor_map(i).c[3].abs();
            if c3 > 1e-12 {
                let d = self.motors[i].device;
                let cap = step_cap(self.step_limit(d));
                step = step.min(STEP_MARGIN * cap * self.tick_rate(d) / c3);
            }
        }
        let e_lim = x.max_velocity.min(step);
        let only_lim = x.max_only_velocity.min(step);
        let low = e_lim.min(only_lim);
        let area = std::f64::consts::PI * x.filament_diameter * x.filament_diameter / 4.0;
        let nominal = x.nozzle_diameter * x.nozzle_diameter / area;
        let rate = (x.max_accel.min(x.max_only_accel) / (1.0 + 2.0 * g))
            .min(low / (2.0 * k))
            .min(nominal * self.cfg.kinematics.max_accel);
        let gj = (g.min(1.0) * x.e_jump).min(low / 8.0);
        Some(AdvanceLimits {
            e_lim,
            only_lim,
            rate,
            jump: gj / g,
            reserve: k * rate + 2.0 * gj,
            reserve_only: k * rate / 2.0 + 1.5 * gj,
            accel_reserve: 2.0 * g * rate,
        })
    }

    /// The filament speed allowed at the junction where a change of
    /// pressure advance from `old` to `next` takes effect inside a run (see
    /// `docs/host-architecture.md`, "Settings").
    ///
    /// With keys `(g, h) = (K/w, w/2)` of the old and the new setting and
    /// the boundary at print time `T`, the advance term of the extruder's
    /// speed is `g_o (q_o(t + h_o) - q_o(t - h_o)) + g_n (q_n(t + h_n) -
    /// q_n(t - h_n))`, `q_o` (`q_n`) the advanced filament speed before
    /// (after) `T` and 0 elsewhere (`crate::shaping`, epochs). Two limits
    /// on the filament speed `q_T` at the junction:
    ///
    /// - Speed: outside `|t - T| <= max(h)` only one term is non-zero and
    ///   it is the single setting's term, bounded as before. Inside, the
    ///   extruder runs at most `(1 + g_o + g_n) Q`, `Q` the largest planned
    ///   filament speed within `2 max(h)` of `T`, and `Q <= q_T + rate W +
    ///   jump (W / w_min + 1)` (`W = 2 max(h)`; `rate` and `jump` the
    ///   larger of the two settings', [`Inner::advance_limits`]; without
    ///   advance the extruder's acceleration and `instantaneous-velocity`).
    ///   So `q_T <= e_lim / (1 + g_o + g_n) - rate W - jump (W / w_min + 1)`.
    /// - Step: each epoch's filament speed is cut off at `T`, so the
    ///   advance term steps at `T - h` and `T + h`: by `(g_n - g_o) q_T`
    ///   each when `h_o = h_n`, else by `g_o q_T` and `g_n q_T` at
    ///   separate times. Each step is held to the extruder's
    ///   `instantaneous-velocity`, as at any junction.
    ///
    /// [`ChangeCap::Wait`] when the speed limit is negative: even a stop at
    /// the boundary would not hold it, so the change waits for the queue.
    pub(crate) fn advance_change_cap(
        &self,
        old: crate::Shaping,
        next: crate::Shaping,
    ) -> ChangeCap {
        let Some(x) = self.active_extruder() else {
            return ChangeCap::Free;
        };
        let (lo, ln) = (
            self.advance_limits_for(&old),
            self.advance_limits_for(&next),
        );
        let (ko, kn) = (old.advance_key(), next.advance_key());
        if ko == kn {
            return ChangeCap::Free;
        }
        // Per side: (e_lim, rate, jump, w).
        let fallback = |w: f64| {
            let area = std::f64::consts::PI * x.filament_diameter * x.filament_diameter / 4.0;
            let rate = x
                .max_accel
                .min(x.max_cross_section / area * self.cfg.kinematics.max_accel);
            (x.max_velocity, rate, x.e_jump, w)
        };
        let get = |l: Option<AdvanceLimits>, sh: crate::Shaping| match l {
            Some(l) => (l.e_lim, l.rate, l.jump, sh.smooth_time),
            None => fallback(f64::INFINITY),
        };
        let (a, b) = (get(lo, old), get(ln, next));
        let e_lim = a.0.min(b.0);
        let rate = a.1.max(b.1);
        let jump = a.2.max(b.2);
        let big_w = 2.0 * ko.1.max(kn.1);
        let w_min = a.3.min(b.3);
        let steps = if w_min.is_finite() && w_min > 0.0 {
            big_w / w_min + 1.0
        } else {
            1.0
        };
        let q = e_lim / (1.0 + ko.0 + kn.0) - rate * big_w - jump * steps;
        if q < 0.0 {
            return ChangeCap::Wait;
        }
        // The steps at `T - h` and `T + h`.
        let dg = if ko.1 == kn.1 || ko.0 == 0.0 || kn.0 == 0.0 {
            (kn.0 - ko.0).abs()
        } else {
            ko.0.max(kn.0)
        };
        let step = if dg > 0.0 {
            x.e_jump / dg
        } else {
            f64::INFINITY
        };
        ChangeCap::Limit(q.min(step))
    }

    /// The cornering parameters `(e_jump, e_window)` pressure advance
    /// needs; `None` when it is off.
    pub(crate) fn advance_junction(&self) -> Option<(f64, f64)> {
        self.advance_limits()
            .map(|l| (l.jump, self.shaping.smooth_time))
    }

    /// A planned move from `from` to `to` (pose) at `feed` under toolhead
    /// limits `k` and cornering `corner`, with every limit along its
    /// direction; `None` for a move of zero length. A planned move is
    /// charged to the segment budget (`seg_budget`) as the next queued
    /// item. Refusals (nothing charged):
    /// extrusion without an extruder, the cold-extrusion guard, too much
    /// filament per mm of path.
    pub(crate) fn move_spec(
        &mut self,
        from: [f64; 4],
        to: [f64; 4],
        feed: f64,
        k: ToolheadLimits,
        corner: &Cornering,
    ) -> Result<Option<MoveSpec>, MachineError> {
        let Some(mut m) = MoveSpec::line(from, to, 1.0, 1.0) else {
            return Ok(None);
        };
        // Refused before anything is queued where the kinematics cannot
        // reach `to` or the line to it (never for the linear kinematics;
        // nothing computed here enters the move).
        let (p0, p1) = ([from[0], from[1], from[2]], [to[0], to[1], to[2]]);
        self.check_line(p0, p1)?;
        self.motors_for(p1, None)?;
        let u = m.dir;
        let only = m.extrude_only();
        let de = to[3] - from[3];
        let x = self.active_extruder();
        if de.abs() > 1e-12 {
            let Some(x) = x else {
                return Err(MachineError::Refused(
                    "the move extrudes, but the printer config has no extruder (a toolhead's `extruder`)".into(),
                ));
            };
            let guard = if x.allow_cold {
                AllowExtrusion.may_extrude()
            } else if let Some(g) = &self.guard {
                g.may_extrude()
            } else if de > 0.0 {
                // Feeding: also a target turned down (`may_feed`).
                // Retractions only need the reading (end G-code retracts
                // after M104 S0).
                self.peripherals.may_feed(x, self.active_heater())
            } else {
                self.peripherals.may_extrude(x, self.active_heater())
            };
            guard.map_err(|r| MachineError::Refused(format!("extrusion refused: {r}")))?;
            if !only && de > 0.0 {
                let area = std::f64::consts::PI * x.filament_diameter * x.filament_diameter / 4.0;
                let cross = de * area / m.length;
                if cross > x.max_cross_section {
                    return Err(MachineError::Refused(format!(
                        "the move extrudes {cross:.3} mm^2 of filament per mm of path, more than \
                         `max-extrude-cross-section` {:.3} (E in mm of filament?)",
                        x.max_cross_section
                    )));
                }
            }
        }
        let mut v = feed;
        let mut a = f64::INFINITY;
        if !only {
            v = v.min(k.velocity);
            a = a.min(k.accel);
            for ax in Axis::ALL {
                let s = u[ax.index()].abs();
                if s > 1e-12 {
                    let c = self.cfg.axis(ax);
                    v = v.min(c.max_velocity / s);
                    a = a.min(c.max_accel / s);
                }
            }
            if let Some((vc, ac)) = self.mixed_axis_caps() {
                for i in 0..3 {
                    let s = u[i].abs();
                    if s > 1e-12 {
                        v = v.min(vc[i] / s);
                        a = a.min(ac[i] / s);
                    }
                }
            }
        }
        if let Some(x) = x {
            let s = u[3].abs();
            if s > 1e-12 {
                if only {
                    v = v.min(x.max_only_velocity / s);
                    a = a.min(x.max_only_accel / s);
                } else {
                    v = v.min(x.max_velocity / s);
                    a = a.min(x.max_accel / s);
                }
            }
        }
        let u3 = [u[0], u[1], u[2]];
        for (i, sc) in self.cfg.steppers.iter().enumerate() {
            // Optional per-motor acceleration (mm/s^2 of motor travel): the
            // motor's share along the move plus the extruder's term, the
            // larger magnitude over the move (`lo == hi`, the signed dot
            // product, for the linear kinematics).
            let s = self.kin.share_along(i, p0, u3, m.length);
            let e = self.motors[i].e * u[3];
            let mm = (s.lo + e).abs().max((s.hi + e).abs());
            if let Some(ma) = sc.max_accel
                && mm > 1e-12
            {
                a = a.min(ma / mm);
            }
        }
        for i in 0..self.motors.len() {
            let map = self.motor_map(i);
            let share = (0..4).map(|j| map.c[j] * u[j]).sum::<f64>().abs();
            if share > 1e-12 {
                let d = &self.devs[self.motors[i].device];
                let f = d.clock.rate.max(1.0) / f64::from(d.info.caps.motion_tick_ticks.max(1));
                // 0.5 % below the cap: wire rounding and the clock-rate
                // estimate. With shaping this stays a bound on the wire
                // (`Inner::mixed_axis_caps`, `Inner::advance_limits`).
                // A motion stage's `max_rate` is kept free.
                let free = STEP_MARGIN * step_cap(self.step_limit(self.motors[i].device)) * f
                    - self.offsets[i].rate_reserve();
                v = v.min(free / share);
            }
        }
        if let (Some(x), Some(al)) = (x, self.advance_limits()) {
            // Pressure advance (`Inner::advance_limits`): every move that
            // turns the extruder leaves room for the advance term, and
            // advanced filament accelerates at `rate` at most. The move is
            // slowed; the advance itself is never clipped.
            let r = u[3].abs();
            if r > 1e-12 {
                if only {
                    v = v.min((al.only_lim - al.reserve_only) / r);
                    a = a.min((x.max_only_accel - al.accel_reserve) / r);
                } else {
                    v = v.min((al.e_lim - al.reserve) / r);
                    if de > 0.0 {
                        a = a.min(al.rate / r);
                    } else {
                        a = a.min((x.max_accel - al.accel_reserve) / r);
                    }
                }
            }
        }
        let seg = self.link_limit(&m, v, a, corner);
        v = v.min(seg.v_limit);
        if !(v.is_finite() && v > 0.0 && a.is_finite() && a > 0.0) {
            return Err(MachineError::Refused(format!(
                "move {from:?} -> {to:?}: no usable speed ({v} mm/s, {a} mm/s^2)"
            )));
        }
        m.v_max = v;
        m.accel = a;
        m.seg_class = seg.classes;
        self.charge_move(&m, &seg);
        Ok(Some(m))
    }

    /// Per motor bucket parameters of the segment budget (`None`: the
    /// queue-time guarantee is off).
    fn bucket_params(&self) -> Vec<Option<crate::seg_budget::BucketParams>> {
        let tq = self.opts.queue.min_queue_time.as_secs_f64();
        self.motors
            .iter()
            .map(|mo| {
                crate::seg_budget::BucketParams::for_depth(
                    self.devs[mo.device].info.caps.queue_depth,
                    tq,
                )
            })
            .collect()
    }

    /// Charge a planned move to the segment budget: each motor it turns
    /// pays its predicted count; the refill it leaves for the next item
    /// is a lower bound of its duration
    /// (`seg_budget::duration_lower_bound` from the entry junction bound
    /// at the final `v_max`, at least the time the budget demanded: the
    /// final `v_max` is at most `length / demanded`).
    fn charge_move(&mut self, m: &MoveSpec, seg: &SegPlan) {
        let lb = crate::seg_budget::duration_lower_bound(m.length, seg.v_entry, m.v_max, m.accel)
            .max(seg.demanded);
        let params = self.bucket_params();
        let cost = &seg.costs;
        self.seg_budget.charge(
            self.motors.len(),
            |i| params[i],
            |i| cost.get(i).copied().unwrap_or(0.0),
            lb,
            *m,
        );
    }

    /// Charge a dwell of `d` s at `pose` to the segment budget: every
    /// motor pays a standing segment per committed part plus one
    /// (`DWELL_PART_S`), and the dwell refills for its whole length (a
    /// dwell skipped by `skip_dwell` still lasts its committed part, 250
    /// ms or more, far longer than a burst takes to refill).
    pub(crate) fn charge_dwell(&mut self, pose: [f64; 4], d: f64) {
        let d = d.max(0.0);
        let cost = 1.0 + d / crate::queue::model::DWELL_PART_S;
        let params = self.bucket_params();
        self.seg_budget.charge(
            self.motors.len(),
            |i| params[i],
            |_| cost,
            d,
            MoveSpec::dwell(pose, d),
        );
    }

    /// The segment budget's sustained rate per motor on device `di`, its
    /// bucket's refill (`seg_budget::BucketParams::for_depth`: 572
    /// segments/s at depth 127, 334 at 64, with 100 ms), segments/s;
    /// infinite when the guarantee is off. What dense motion runs at once
    /// the burst is spent (telemetry's `seg_rate_queue_per_s`).
    pub(crate) fn seg_budget_rate(&self, di: usize) -> f64 {
        crate::seg_budget::BucketParams::for_depth(
            self.devs[di].info.caps.queue_depth,
            self.opts.queue.min_queue_time.as_secs_f64(),
        )
        .map_or(f64::INFINITY, |p| p.rate)
    }

    /// Device `di`'s segment-rate limits: (the kept queue over the
    /// guarantee, `QUEUE_FILL x depth / min_queue_time`, the most segments
    /// per second one motor may start in any span of the guarantee: the
    /// resonance pre-flight's window bound; the device's link, as
    /// [`Inner::link_limit`] uses it), segments/s; infinite when off.
    pub(crate) fn seg_rate_limits(&self, di: usize) -> (f64, f64) {
        use crate::queue::model::*;
        let frac = self.opts.queue.link_fraction;
        let tq = self.opts.queue.min_queue_time.as_secs_f64();
        let bus = |d: &DeviceConfig| match &d.link.transport {
            Transport::Can { interface, .. } => interface.clone(),
            _ => String::new(),
        };
        let dc = &self.cfg.devices[di];
        let depth = f64::from(self.devs[di].info.caps.queue_depth);
        let rate_q = if tq > 0.0 {
            QUEUE_FILL * depth / tq
        } else {
            f64::INFINITY
        };
        let rate_link = if frac <= 0.0 {
            f64::INFINITY
        } else if let Some(br) = dc.can_bitrate {
            let sharing = self
                .cfg
                .devices
                .iter()
                .filter(|x| x.can_bitrate.is_some() && bus(x) == bus(dc))
                .count()
                .max(1);
            f64::from(br) / CAN_BITS_PER_FRAME / CAN_FRAMES_PER_SEGMENT * frac / sharing as f64
        } else {
            // 10 bits per byte on the wire (start, 8 data, stop).
            let bytes = match (dc.link.kind, dc.uart_baud) {
                (kiseki_config::LinkClass::Uart, Some(b)) => f64::from(b) / 10.0,
                (kiseki_config::LinkClass::Uart, None) => UART_DEFAULT_BAUD / 10.0,
                _ => USB_USABLE_BYTES_PER_S,
            };
            bytes / SERIAL_BYTES_PER_SEGMENT * frac
        };
        (rate_q, rate_link)
    }

    /// Link throughput and the queue-time segment budget as velocity
    /// limits (`docs/host-architecture.md`, "Segment rate limits"), for a
    /// move `m` whose other limits allow `v_in` at acceleration `accel`.
    ///
    /// * Class: per motor the move turns, how it starts
    ///   (`seg_budget::SegClass`): from rest when the entry junction bound
    ///   is zero (`v_entry` below), cornered when the motor's velocity step
    ///   at the entry corner (at `v_in`, an upper bound of the junction
    ///   speed) exceeds what merging absorbs (the merge tolerance, at least
    ///   `KINK_TOLERANCE`, µsteps per sample), else smooth. Its predicted
    ///   segment count `n_m` is the motor's learned density in that class
    ///   (`seg_density`, learned at commit in the class stored with the
    ///   move).
    /// * Queue time: each motor's bucket (`seg_budget`) holds `t_m` tokens
    ///   after the previous item's refill; where `n_m > t_m` the move must
    ///   last at least `(n_m - t_m) / rate`, so `v <= L rate / (n_m - t_m)`.
    /// * Link: per device `rate_link = capacity x link_fraction` in
    ///   segments/s (CAN: bit rate / `CAN_BITS_PER_FRAME` /
    ///   `CAN_FRAMES_PER_SEGMENT`, shared by the devices on the bus; USB:
    ///   `USB_USABLE_BYTES_PER_S`; UART: the link's `baud=` / 10, both over
    ///   `SERIAL_BYTES_PER_SEGMENT`), `v <= L rate_link / Σ n_m`.
    ///
    /// The limit is quantised down to `LIMIT_QUANTUM` steps so short moves
    /// of slightly different lengths cruise at one speed; the budget is
    /// charged with the move's final `v_max` (`Inner::charge_move`), so a
    /// lower speed only lengthens its refill.
    ///
    /// `v_entry` bounds the move's entry speed from above: the junction
    /// speed with the previous queued item at `v_in` (the junction limit
    /// only grows with the move's `v_max`) without the extruder's jump
    /// limit (which only lowers it), 0 with nothing before it.
    pub(crate) fn link_limit(
        &self,
        m: &MoveSpec,
        v_in: f64,
        accel: f64,
        corner: &Cornering,
    ) -> SegPlan {
        use crate::queue::model::*;
        use crate::seg_budget::{SegClass, SegClasses};
        let v_entry = match &self.seg_budget.prev {
            None => 0.0,
            Some(p) => {
                let mut c = *corner;
                c.e_jump = f64::INFINITY;
                c.e_window = 0.0;
                let mut cur = *m;
                cur.v_max = v_in;
                cur.accel = accel;
                crate::lookahead::junction_speed(p, &cur, &c)
            }
        };
        let from_rest = v_entry <= crate::lookahead::EPS;
        let params = self.bucket_params();
        let mut classes = SegClasses::default();
        let mut costs = vec![0.0; self.motors.len()];
        let mut demanded = 0.0f64;
        let mut v = f64::INFINITY;
        for (di, dc) in self.cfg.devices.iter().enumerate() {
            let caps = &self.devs[di].info.caps;
            let period =
                f64::from(caps.motion_tick_ticks.max(1)) / self.devs[di].clock.rate.max(1.0);
            let (_, rate_link) = self.seg_rate_limits(di);
            let mut sum = 0.0;
            for i in (0..self.motors.len()).filter(|&i| self.motors[i].device == di) {
                let c = self.motor_map(i).c;
                let g = (0..4).map(|j| c[j] * m.dir[j]).sum::<f64>();
                // A joined group's follower sends no segments (the group's
                // stream is its leader's): it costs nothing.
                if g.abs() < 1e-12 || self.is_follower(i) {
                    continue;
                }
                let kink = self.last_dir.is_some_and(|p| {
                    let gp = (0..4).map(|j| c[j] * p[j]).sum::<f64>();
                    let tol = self
                        .opts
                        .queue
                        .merge_tolerance
                        .unwrap_or(dc.merge_tolerance)
                        .max(crate::trajectory::KINK_TOLERANCE);
                    (g - gp).abs() * v_in * period > tol
                });
                let class = if i >= SegClasses::MAX_MOTORS {
                    SegClass::Cornered
                } else if from_rest {
                    SegClass::FromRest
                } else if kink {
                    SegClass::Cornered
                } else {
                    SegClass::Smooth
                };
                classes.set(i, class);
                let ci = class.index().unwrap_or(0);
                let d = self.seg_density.get(i).copied().unwrap_or(DENSITY_PRIORS);
                let mut n = d[ci];
                if params[i].is_some_and(|p| !p.full) {
                    // Below full depth: safe rather than fast. From rest and
                    // cornered at the old worst case; smooth at the motor's
                    // density over all moves, whose corners and stops keep
                    // it above what slow smooth stretches teach (the smooth
                    // count grows with speed, so a smooth density learned
                    // on a slow stretch lets a fast one through).
                    n = match class {
                        SegClass::FromRest => SHALLOW_CORNER_SEGMENTS,
                        SegClass::Cornered => n.max(SHALLOW_CORNER_SEGMENTS),
                        _ => n.max(d[crate::seg_budget::ALL_MOVES]),
                    };
                }
                costs[i] = n;
                sum += n;
                if let Some(p) = params[i] {
                    // Full depth: the move lasts at least what the bucket
                    // lacks. Below it only a move from rest spends the
                    // burst; every other move lasts what its whole count
                    // takes at the rate (it never spends tokens, so the
                    // stale count of a fast stretch cannot use a burst
                    // saved on a slow one).
                    let short = n - self.seg_budget.available(i, p);
                    let need = if p.full || class == SegClass::FromRest {
                        short
                    } else {
                        n
                    };
                    if need > 0.0 {
                        let t = need / p.rate;
                        demanded = demanded.max(t);
                        v = v.min(m.length / t);
                    }
                }
            }
            if sum > 0.0 {
                v = v.min(m.length * rate_link / sum);
            }
        }
        if v.is_finite() && v > 0.0 {
            let step = LIMIT_QUANTUM.ln();
            v = (step * (v.ln() / step).floor()).exp();
        }
        SegPlan {
            v_limit: v,
            classes,
            costs,
            v_entry,
            demanded,
        }
    }

    /// One service pass: pump every device's events (a fault is an
    /// error), check the hub links, and take a clock sample on every device
    /// whose last one is older than the interval. `skip_events` devices'
    /// events are left queued (an operation is reading them).
    ///
    /// Faulted: liveness only. Every device whose link works keeps hearing
    /// from the host (a fire-and-forget clock request every
    /// `HOST_ALIVE_INTERVAL`), so no device releases its drivers at its
    /// host-loss timeout while the host is alive (Z keeps holding while the
    /// user investigates); events are discarded, nothing faults again.
    pub(crate) fn service(&mut self, skip_events: &[usize]) -> Result<(), Lost> {
        if matches!(self.state, State::Faulted(_)) {
            let replies = self.liveness();
            // Told to the owner; the machine keeps its first fault.
            let _ = self.stop_pressed();
            self.faulted_release_check(&replies);
            // Readings and monitoring go on; heaters stay off (no control,
            // duty 0 only: liveness traffic never re-enables one).
            self.faulted_tasks();
            return Ok(());
        }
        self.reset_faulted_release();
        // A press whose fault event another reader took.
        if let Some(l) = self.stop_pressed() {
            return Err(l);
        }
        self.thermal_pass()?;
        if !matches!(
            self.state,
            State::Connected | State::Configured | State::Ready
        ) {
            return self.run_periodic();
        }
        for i in 0..self.devs.len() {
            let lost = |reason: String| Lost {
                device: Some(i),
                reason,
            };
            if let Some(e) = self.hub.link_failed(i) {
                return Err(lost(format!("device `{}` link lost: {e}", self.dname(i))));
            }
            if !skip_events.contains(&i) {
                let name = self.dname(i);
                let d = &mut self.devs[i];
                d.client
                    .pump(Duration::ZERO)
                    .map_err(|e| lost(format!("device `{name}`: {e}")))?;
                for ev in d.client.drain_events() {
                    if let Event::Fault(f) = ev {
                        return Err(lost(format!(
                            "device `{name}` fault {:?} ({:?}, {:?})",
                            f.code, f.source, f.severity
                        )));
                    }
                }
            }
            if self.clock().elapsed(self.last_sample[i]) >= self.lifeline_interval() {
                self.sample(i)?;
            }
            self.take_link_stats(i);
            self.ask_link_stats(i);
        }
        // Periodic host tasks: every wait loop of the machine runs this pass.
        self.run_periodic()
    }

    /// When the pending faulted release fires (see [`Status::release_in`]).
    pub(crate) fn release_at(&self) -> Option<Instant> {
        if !matches!(self.state, State::Faulted(_)) || self.release_started_at.is_some() {
            return None;
        }
        let t = self.cfg.machine.faulted_release?;
        self.faulted_at.map(|a| a + t)
    }

    /// Faulted for `faulted-release-timeout`: release every driver on every
    /// reachable device, once per fault (user decision 2026-11-26: faults
    /// keep the drivers enabled until then).
    ///
    /// Never waits: per device the release requests are sent
    /// fire-and-forget and their replies picked up by later service passes
    /// (`liveness` hands them over), so one silent device delays nobody; a
    /// device is released only when every motor confirmed, and retried
    /// every [`RELEASE_RETRY`] until it does.
    fn faulted_release_check(&mut self, replies: &[(usize, VarSeq, EnableResult)]) {
        let now = self.clock().now();
        if self.faulted_at.is_none() {
            self.faulted_at = Some(now);
        }
        if self.release_started_at.is_none() {
            let Some(at) = self.release_at() else { return };
            if now < at {
                return;
            }
            self.release_started_at = Some(now);
            for i in 0..self.devs.len() {
                let has = self.motors.iter().any(|m| m.device == i);
                self.release[i] = if has {
                    DevRelease::Pending(now)
                } else {
                    DevRelease::Done
                };
            }
            note!(
                "machine: Faulted for {:?}: releasing every driver",
                self.cfg.machine.faulted_release.unwrap_or_default()
            );
        }
        for &(i, seq, r) in replies {
            if let DevRelease::Sent(seqs, retry) = &self.release[i] {
                let VarSeq::Seq1(s) = seq else { continue };
                if !seqs.contains(&s) {
                    continue;
                }
                if r.is_err() {
                    self.release[i] = DevRelease::Pending(*retry);
                    continue;
                }
                let left: Vec<u8> = seqs.iter().copied().filter(|x| *x != s).collect();
                self.release[i] = if left.is_empty() {
                    for m in self.motors.iter().filter(|m| m.device == i) {
                        self.peripherals.set_motor(&m.stepper, false);
                    }
                    DevRelease::Done
                } else {
                    DevRelease::Sent(left, *retry)
                };
            }
        }
        for i in 0..self.devs.len() {
            let due = match &self.release[i] {
                DevRelease::Pending(t) | DevRelease::Sent(_, t) => *t <= now,
                _ => false,
            };
            if !due || self.hub.link_failed(i).is_some() {
                continue;
            }
            let mut seqs = Vec::new();
            for m in self.motors.iter().filter(|m| m.device == i) {
                if let Ok(seq) = self.devs[i]
                    .client
                    .send_request::<MotorEnableEp>(&MotorEnable {
                        motor: m.index,
                        enable: false,
                    })
                {
                    seqs.push(seq);
                }
            }
            self.release[i] = DevRelease::Sent(seqs, now + RELEASE_RETRY);
        }
        if self.fault_released_at.is_none() && self.release.iter().all(|r| *r == DevRelease::Done) {
            self.fault_released_at = Some(now);
            note!("machine: every driver released");
        }
    }

    /// Forget the faulted-release state (not Faulted any more, or a new fault).
    fn reset_faulted_release(&mut self) {
        self.faulted_at = None;
        self.release_started_at = None;
        self.fault_released_at = None;
        self.release.fill(DevRelease::Idle);
    }

    /// Add the filament the active extruder fed since the last look to what
    /// its heater melts (for the runaway rules).
    fn note_filament(&mut self) {
        let now = self.clock().now();
        if now < self.filament_due {
            return;
        }
        self.filament_due = now + FILAMENT_EVERY;
        let Some((heater, area, i)) = self.toolheads.active_of(&self.cfg).and_then(|t| {
            let x = t.extruder.as_ref()?;
            let area = std::f64::consts::PI * x.filament_diameter * x.filament_diameter / 4.0;
            Some((t.heater.clone()?, area, *x.steppers.first()?))
        }) else {
            return;
        };
        let m = &self.motors[i];
        let mm = m.mm_at(self.live_raw(i)) - m.offset_mm;
        let fed = self.filament.feed(mm) * area;
        if let Some(h) = self
            .peripherals
            .heaters
            .iter_mut()
            .find(|h| h.cfg.name == heater)
        {
            h.fed += fed;
        }
    }

    /// Thermal reports: control, outputs, host-side runaway rules. An
    /// alarm faults the machine (every heater off).
    pub(crate) fn thermal_pass(&mut self) -> Result<(), Lost> {
        if !matches!(
            self.state,
            State::Connected | State::Configured | State::Ready
        ) {
            return Ok(());
        }
        self.note_filament();
        match self.peripherals.process(&mut self.devs, true) {
            Some(reason) => Err(Lost {
                device: None,
                reason,
            }),
            None => Ok(()),
        }
    }

    /// Every heater off now (any machine fault, shutdown).
    pub(crate) fn heaters_off(&mut self) {
        let Inner {
            peripherals,
            devs,
            hub,
            ..
        } = self;
        peripherals.all_off(devs, &|i| hub.link_failed(i).is_some());
    }

    /// [`Inner::heaters_off`] for the public all-off: the same pass, its
    /// unsent zero duties as `device `d`: heater `h`: why`.
    pub(crate) fn heaters_off_checked(&mut self) -> Vec<String> {
        let errs = {
            let Inner {
                peripherals,
                devs,
                hub,
                ..
            } = &mut *self;
            peripherals.all_off_checked(devs, &|i| hub.link_failed(i).is_some())
        };
        errs.into_iter()
            .map(|(d, h, w)| format!("device `{}`: heater `{h}`: {w}", self.dname(d)))
            .collect()
    }

    /// `with-motors` fans to idle as the host leaves (after the release).
    pub(crate) fn motor_fans_idle(&mut self) {
        let Inner {
            peripherals,
            devs,
            hub,
            ..
        } = self;
        peripherals.motor_fans_idle(devs, &|i| hub.link_failed(i).is_some());
    }

    /// The clock-sample interval as used: `clock_interval`, at most the
    /// lifeline rule's period (the samples are the session's lifeline).
    pub(crate) fn lifeline_interval(&self) -> Duration {
        self.opts
            .clock_interval
            .min(kiseki_host::LIFELINE_MAX_PERIOD)
    }

    /// Keep every reachable device's host-loss timer fed without waiting
    /// for answers (see [`Inner::service`] in Faulted).
    /// Returns the motor-enable replies found among the discarded events
    /// (the faulted release's confirmations).
    pub(crate) fn liveness(&mut self) -> Vec<(usize, VarSeq, EnableResult)> {
        let clk = self.clock();
        let mut replies = Vec::new();
        for i in 0..self.devs.len() {
            if self.hub.link_failed(i).is_some() {
                continue;
            }
            let c = &mut self.devs[i].client;
            let _ = c.pump(Duration::ZERO);
            for ev in c.drain_events() {
                if let Event::Response { key, seq, body, .. } = &ev
                    && *key == MotorEnableEp::RESP_ID
                    && let Ok(r) = decode::<EnableResult>(body)
                {
                    replies.push((i, *seq, r));
                }
            }
            self.take_link_stats(i);
            let c = &mut self.devs[i].client;
            if clk.elapsed(self.last_alive[i]) >= kiseki_host::HOST_ALIVE_INTERVAL {
                let _ = c.send_alive();
                self.last_alive[i] = clk.now();
            }
        }
        replies
    }

    fn sample(&mut self, i: usize) -> Result<(), Lost> {
        let d = &mut self.devs[i];
        // A random wait of up to one USB frame first: the service passes
        // run on a fixed grid, which would meet the same phase of the
        // link's poll frame every time (ksk-23tv).
        let dither = kiseki_host::clock::sample_dither(d.client.clock());
        d.client.clock().sleep(dither);
        match d.client.clock_sample() {
            Ok((t0, tick, t1)) => {
                d.clock.add(t0, tick, t1);
                self.last_sample[i] = self.clock().now();
                self.clock_samples += 1;
                Ok(())
            }
            Err(e) => Err(Lost {
                device: Some(i),
                reason: format!(
                    "device `{}` stopped answering ({e})",
                    self.cfg.devices[i].name
                ),
            }),
        }
    }

    /// Bring `d`'s clock model within the move policy (age, uncertainty).
    /// A device that does not answer is `Err(Ok(lost))`; a model that stays
    /// too poor is `Err(Err(refusal))` (nothing was sent).
    pub(crate) fn ensure_clock(&mut self, d: usize) -> Result<(), Result<Lost, String>> {
        // Check, then up to 3 re-syncs each followed by a check (the last
        // re-sync used to go unchecked: a model it made good was refused).
        for i in 0..=3 {
            let now = self.clock().now();
            let c = &self.devs[d].clock;
            if c.age(now) <= self.opts.max_age && c.uncertainty(now) <= self.clock_limit(d) {
                return Ok(());
            }
            if i == 3 {
                break;
            }
            let name = self.dname(d);
            self.devs[d]
                .sync_clock(8, Duration::from_millis(2))
                .map_err(|e| {
                    Ok(Lost {
                        device: Some(d),
                        reason: format!("device `{name}`: clock sync: {e}"),
                    })
                })?;
            self.last_sample[d] = self.clock().now();
        }
        let u = self.devs[d].clock.uncertainty(self.clock().now());
        Err(Err(format!(
            "device `{}`: clock model too poor ({u:?} after 3 re-syncs, limit {:?}); try again",
            self.dname(d),
            self.clock_limit(d)
        )))
    }

    /// Device `d`'s clock uncertainty limit (its config's
    /// `max-clock-uncertainty-us`, or the options' override).
    pub(crate) fn clock_limit(&self, d: usize) -> Duration {
        self.opts
            .max_uncertainty
            .unwrap_or(Duration::from_micros(u64::from(
                self.cfg.devices[d].max_clock_uncertainty_us,
            )))
    }

    /// Enter [`State::Faulted`]: halt every reachable device, lose homing.
    pub(crate) fn fault(&mut self, reason: String) {
        self.fault_lost(Lost {
            device: None,
            reason,
        });
    }

    /// [`Inner::fault`] for a known culprit: the healthy devices are halted
    /// first and only their replies are awaited. Returns the error to hand
    /// back.
    pub(crate) fn fault_lost(&mut self, l: Lost) -> MachineError {
        // Whatever ended because a button was pressed says so.
        let l = self.stop_pressed().unwrap_or(l);
        if !matches!(self.state, State::Shutdown) {
            // Heaters off on ANY machine fault, before the halts.
            self.heaters_off();
            self.halt_all(l.device);
            self.history_fault();
            self.note_keepalive_lost();
            self.note_segment_lost();
            self.homed = [false; 3];
            self.refs.all_unhomed();
            if matches!(self.state, State::Faulted(_)) {
                self.reference_lost(Which::All, MotorChange::Faulted);
            } else {
                self.reference_changed(Which::All, MotorChange::Faulted);
            }
            if let Some(p) = self.eddy_probe.as_mut() {
                p.session = None;
            }
            if !matches!(self.state, State::Faulted(_)) {
                // An operation ended by a pending halt (no device to blame)
                // faults with the halt's reason, not its own "aborted".
                let reason = match l.device {
                    None => self.halt_gate.pending(),
                    Some(_) => None,
                };
                self.state = State::Faulted(reason.unwrap_or_else(|| l.reason.clone()));
                self.reset_faulted_release();
                self.faulted_at = Some(self.clock().now());
            }
            // Every fault, under the machine lock: pending items are
            // dropped, queue callers and waiters get the error, the motion
            // thread drops its window at its next pass.
            self.settle_offset_controls();
            let mut s = self.queue.lock();
            s.pending.clear();
            s.tail = None;
            s.last = None;
            s.stopped = None;
            s.fault_gen += 1;
            s.fault = Some(l.reason.clone());
            s.kicked = true;
            drop(s);
            self.queue.notify_all();
        }
        MachineError::Faulted(l.reason)
    }

    /// A device that stopped a group on a lost keepalive (its
    /// `group/stopped` said so): a short line and one indented line per
    /// fact (what it saw of the arming, its link's receive counters read
    /// now, the relay), on stderr and as one warning event (`docs/triggered-stops.md` "Keepalive").
    fn note_keepalive_lost(&mut self) {
        for i in 0..self.devs.len() {
            let Some(s) = self.devs[i].client.take_keepalive_lost() else {
                continue;
            };
            let stats = self.read_link_stats(i);
            let mut msg =
                keepalive_lost_text(&self.dname(i), &s, stats.as_ref(), self.devs[i].clock.rate);
            match self.hub.take_keepalive_lost(i, s.group) {
                Some(t) => msg += &relay_timing_text(&t, |d| self.dname(d)),
                None => msg += "\n  relay: no route for this arming",
            }
            note!("machine: {msg}");
            self.late_warnings.push(msg);
        }
    }

    /// A run that ended on a lost segment: the device's link counters, read
    /// now, on stderr and as one warning event.
    fn note_segment_lost(&mut self) {
        let Some((i, what)) = self.segment_lost.take() else {
            return;
        };
        let stats = self.read_link_stats(i);
        let msg = format!(
            "device `{}`: {what}{}",
            self.dname(i),
            link_stats_text(stats.as_ref(), self.devs[i].clock.rate)
        );
        note!("machine: {msg}");
        self.late_warnings.push(msg);
    }

    /// Device `i`'s link counters, waited for; `None` when its link failed
    /// or it does not answer.
    fn read_link_stats(&mut self, i: usize) -> Option<LinkStats> {
        if self.hub.link_failed(i).is_some() {
            return None;
        }
        let st = self.devs[i].client.request::<LinkStatsEp>(&()).ok()?;
        self.link_stats[i] = Some((self.clock().now(), st));
        Some(st)
    }

    /// While the telemetry tap runs, ask device `i` for its link counters
    /// every [`LINK_STATS_INTERVAL`] (fire and forget: the reply is taken
    /// from the events, [`Inner::take_link_stats`]).
    fn ask_link_stats(&mut self, i: usize) {
        let now = self.clock().now();
        if !self.link_stats_wanted
            || self.link_stats_at[i]
                .is_some_and(|t| now.saturating_duration_since(t) < LINK_STATS_INTERVAL)
            || self.hub.link_failed(i).is_some()
        {
            return;
        }
        self.link_stats_at[i] = Some(now);
        let _ = self.devs[i].client.send_request::<LinkStatsEp>(&());
    }

    /// Keep device `i`'s newest `kiseki/link/stats` reply, if one came
    /// (the client holds it whichever loop drained the link).
    fn take_link_stats(&mut self, i: usize) {
        if let Some(st) = self.devs[i].client.take_link_stats() {
            let now = self.clock().now();
            self.link_stats[i] = Some((now, st));
        }
    }

    /// Halt: post the request to every device whose link works (the
    /// `culprit`, if known, last), then collect the replies of the others
    /// (at most 200 ms each); the culprit's reply is not awaited.
    pub(crate) fn halt_all(&mut self, culprit: Option<usize>) {
        let mut order: Vec<usize> = (0..self.devs.len())
            .filter(|&i| Some(i) != culprit)
            .collect();
        order.extend(culprit);
        let mut sent = Vec::new();
        for i in order {
            if self.hub.link_failed(i).is_none()
                && let Ok(seq) = self.devs[i].client.send_request::<HaltEp>(&Halt)
            {
                sent.push((i, seq));
            }
        }
        for (i, seq) in sent {
            if Some(i) == culprit {
                continue;
            }
            let c = &mut self.devs[i].client;
            let t = c.timeout;
            c.timeout = t.min(Duration::from_millis(200));
            let _ = c.wait_raw(HaltEp::RESP_ID, seq, HaltEp::PATH);
            c.timeout = t;
        }
    }

    pub(crate) fn release_all(&mut self) -> Result<(), (String, HostError)> {
        match self.release_each().into_iter().next() {
            Some((d, _, e)) => Err((self.dname(d), e)),
            None => Ok(()),
        }
    }

    /// Release every motor on a device whose link works; every refusal or
    /// missing answer, in motor order: `(device, stepper, error)`.
    pub(crate) fn release_each(&mut self) -> Vec<(usize, String, HostError)> {
        // Before the first request: one whose answer is lost may have
        // released its motor.
        self.reference_lost(Which::All, MotorChange::Disabled);
        self.refs.all_unhomed();
        let mut released = Vec::new();
        let mut failed = Vec::new();
        for i in 0..self.motors.len() {
            let (d, m) = (self.motors[i].device, self.motors[i].index);
            if self.hub.link_failed(d).is_some() {
                continue;
            }
            let name = self.motors[i].stepper.clone();
            match self.devs[d].client.enable_motor(m, false) {
                Ok(_) => {
                    self.peripherals.set_motor(&name, false);
                    released.push(i);
                }
                Err(e) => failed.push((d, name, e)),
            }
        }
        self.motor_event(MotorChange::Disabled, None, &released);
        // Released motors lose what Z tilt tracked (max-skew restarts),
        // but only once the release is known to have worked: a motor left
        // energised keeps its racking, which is then unknown.
        self.zt_skew = if failed.is_empty() {
            Some(vec![0.0; self.motors.len()])
        } else {
            None
        };
        failed
    }

    /// Set the host's per-stepper "driver energised" state (what motor
    /// fans follow) from what the devices report. A motor whose state
    /// cannot be read counts as energised: the fan errs on the on side.
    pub(crate) fn seed_motor_state(&mut self) {
        for i in 0..self.motors.len() {
            let on = self.read_position(i).map_or(true, |p| p.enabled);
            let name = self.motors[i].stepper.clone();
            self.peripherals.set_motor(&name, on);
        }
    }

    pub(crate) fn read_position(&mut self, i: usize) -> Result<PositionReport, Lost> {
        let (d, m) = (self.motors[i].device, self.motors[i].index);
        let dn = self.dname(d);
        let lost = |reason: String| Lost {
            device: Some(d),
            reason,
        };
        self.devs[d]
            .client
            .request::<kiseki_proto::Position>(&GetPosition { motor: m })
            .map_err(|e| lost(format!("device `{dn}`: {e}")))?
            .map_err(|e| lost(format!("device `{dn}`: position: {e:?}")))
    }

    /// A halt requested while a recover runs ends the recover where it is
    /// (it is checked between every device request and before the
    /// alignment move): the machine stays Faulted and the halt, which runs
    /// next, halts every device again.
    fn recover_halt_point(&self) -> Result<(), MachineError> {
        match self.halt_gate.pending() {
            Some(r) => Err(MachineError::Faulted(r)),
            None => Ok(()),
        }
    }

    fn recover(&mut self) -> Result<(), MachineError> {
        for i in 0..self.devs.len() {
            self.recover_halt_point()?;
            if let Some(e) = self.hub.link_failed(i) {
                return Err(MachineError::Faulted(format!(
                    "device `{}` link lost ({e}): restart the machine",
                    self.dname(i)
                )));
            }
            let dn = self.dname(i);
            self.devs[i]
                .client
                .clear_fault()
                .map_err(|e| MachineError::Device {
                    device: dn.clone(),
                    source: e,
                })?;
            self.devs[i].client.drain_events();
        }
        // Pressed since the check: latched again on its device.
        if let Some(l) = self.stop_pressed() {
            return Err(l.into());
        }
        let mut enabled = 0;
        let mut configured = true;
        for i in 0..self.motors.len() {
            let clk = self.clock();
            let t0 = clk.now();
            let p = loop {
                self.recover_halt_point()?;
                let p = self.read_position(i)?;
                if !p.moving || clk.elapsed(t0) > Duration::from_secs(2) {
                    break p;
                }
                // The other devices must keep hearing from the host.
                self.liveness();
                self.faulted_tasks();
                clk.sleep(Duration::from_millis(5));
            };
            if p.moving {
                return Err(MachineError::Faulted(format!(
                    "stepper `{}` still moving after the halt",
                    self.motors[i].stepper
                )));
            }
            self.motors[i].raw = p.position;
            enabled += usize::from(p.enabled);
            let name = self.motors[i].stepper.clone();
            self.peripherals.set_motor(&name, p.enabled);
            let (d, m) = (self.motors[i].device, self.motors[i].index);
            if let Ok(Some(info)) = self.devs[d].client.driver_info(m) {
                configured &= info.configured;
            }
        }
        // The grouping as the device holds it, with each follower's `K` from
        // the positions just read: nothing of the host's earlier belief (a
        // lost switch reply, a device reset) survives a recover.
        self.groups_reread()
            .map_err(|why| MachineError::Faulted(format!("recover: {why}")))?;
        for i in 0..self.devs.len() {
            self.recover_halt_point()?;
            // 8 samples 50 ms apart (a 350 ms fit): after a long fault the
            // model starts over (ksk-c539) and a fit over a few ms has no
            // useful uncertainty a second ahead (clock.rs test). Eight
            // samples count with half their round trip each (ksk-23tv),
            // so the first move's check usually re-syncs once more. One
            // sample at a time with a halt point every 10 ms, so a halt stays
            // prompt.
            for k in 0..8 {
                if k > 0 {
                    for _ in 0..5 {
                        self.clock().sleep(Duration::from_millis(10));
                        self.recover_halt_point()?;
                    }
                }
                self.devs[i]
                    .sync_clock(1, Duration::ZERO)
                    .map_err(|e| MachineError::Device {
                        device: self.cfg.devices[i].name.clone(),
                        source: e,
                    })?;
            }
            self.last_sample[i] = self.clock().now();
        }
        self.recover_halt_point()?;
        // An abort (not a halt) requested before this point is dropped;
        // a pending halt keeps the flag raised (and was refused above).
        self.clear_abort();
        self.homed = [false; 3];
        self.peripherals.alarm = None;
        // Deliberate re-arm of every heater (off, targets 0).
        let names: Vec<String> = self.cfg.devices.iter().map(|d| d.name.clone()).collect();
        let Inner {
            peripherals, devs, ..
        } = &mut *self;
        peripherals.rearm(devs, &names)?;
        // A device that reset lost its load-cell configuration: sent again.
        self.load_cells_reconfigure(Self::recover_halt_point)?;
        // A driver left at its homing settings (failed restore) counts as
        // unconfigured: released, set up again before it is energised.
        self.state = if !configured || self.drivers_stale {
            if self.drivers_stale {
                self.release_all().map_err(|(d, e)| MachineError::Device {
                    device: d,
                    source: e,
                })?;
            }
            State::Connected
        } else if enabled == self.motors.len() {
            State::Ready
        } else {
            self.release_all().map_err(|(d, e)| MachineError::Device {
                device: d,
                source: e,
            })?;
            State::Configured
        };
        // The positions read above replace what the fault left the host with.
        self.reference_changed(Which::All, MotorChange::Recovered);
        self.history_restart();
        // A `SET_TMC_FIELD` TOFF stays in the drivers (a recover writes no
        // driver register): say so, as the motors may be unpowered. In
        // Connected the next bring-up writes the config's values.
        if self.state != State::Connected {
            let toff_notes = self.toff_overrides_note();
            self.late_warnings.extend(toff_notes);
        }
        if self.state == State::Ready {
            self.align()?;
            // Ready has every group joined (a group split for a Z tilt
            // correction when the fault came): refused or unanswered, the
            // machine stays Faulted with the reason.
            if let Err(why) = self.join_all() {
                return Err(self.fault_lost(Lost {
                    device: None,
                    reason: format!("recover: {why}"),
                }));
            }
        }
        Ok(())
    }

    /// Move every motor that is not in the middle of its microstep there
    /// (`n + 1/2`, staying in the same microstep: no step is emitted). The
    /// device starts at position 0, the edge of a microstep, where a motor
    /// and its inverted twin would round apart by one microstep on their
    /// first move.
    pub(crate) fn align(&mut self) -> Result<(), MachineError> {
        let half = RawPosition::from(ONE / 2);
        let targets: Vec<(usize, RawPosition)> = (0..self.motors.len())
            .filter_map(|i| {
                let r = self.motors[i].raw;
                let mid =
                    ((r >> kiseki_motion_eval::FRAC_BITS) << kiseki_motion_eval::FRAC_BITS) + half;
                (r != mid).then_some((i, mid))
            })
            .collect();
        if targets.is_empty() {
            return Ok(());
        }
        // Half a microstep over 4 ms (or one tick) per motor.
        let prof = Profile {
            distance: 0.0,
            peak: 0.0,
            accel: 0.0,
            ta: 0.002,
            tc: 0.0,
        };
        self.execute_raw(&targets, &prof, true).map(|_| ())
    }

    /// Limits for a straight move along unit direction `u`: toolhead
    /// limits, each axis's limit over its share, and each moving motor's
    /// device step limit (`Capabilities::max_steps_per_tick`). `at`: the
    /// move's start (motor frame) and length when the toolhead position is
    /// known (each motor's share along the move,
    /// [`KinematicsModel::share_along`]); `None` for moves planned without
    /// one (homing approaches and back-offs, `force_move`, Z tilt's motor
    /// corrections: [`KinematicsModel::const_share`]).
    pub(crate) fn limits(
        &self,
        at: Option<([f64; 3], f64)>,
        u: [f64; 3],
        feed: f64,
        accel: Option<f64>,
    ) -> (f64, f64) {
        let k = &self.cfg.kinematics;
        let mut v = feed.min(k.max_velocity);
        let mut a = accel.unwrap_or(k.max_accel).min(k.max_accel);
        for ax in Axis::ALL {
            let s = u[ax.index()].abs();
            if s > 1e-12 {
                let c = self.cfg.axis(ax);
                v = v.min(c.max_velocity / s);
                a = a.min(c.max_accel / s);
            }
        }
        for (i, m) in self.motors.iter().enumerate() {
            let share = match at {
                // Along the move: the larger magnitude over it.
                Some((from, len)) => {
                    let s = self.kin.share_along(i, from, u, len);
                    s.lo.abs().max(s.hi.abs())
                }
                // No position (homing, a blind or a motor-space move): the
                // constant shares (the row entries for the linear
                // kinematics). A motor without one along `u` cannot be
                // planned: an infinite share, so speed 0, which the
                // planner refuses.
                None => {
                    let c = Axis::ALL.map(|ax| self.kin.const_share(i, ax));
                    if (0..3).any(|j| c[j].is_none() && u[j] != 0.0) {
                        f64::INFINITY
                    } else {
                        let r = c.map(|x| x.unwrap_or(0.0));
                        (r[0] * u[0] + r[1] * u[1] + r[2] * u[2]).abs()
                    }
                }
            };
            if share > 1e-12 {
                let d = &self.devs[m.device];
                let f = d.clock.rate.max(1.0) / f64::from(d.info.caps.motion_tick_ticks.max(1));
                v = v.min(step_cap(self.step_limit(m.device)) * f / (m.spm * share));
            }
        }
        (v, a)
    }

    /// Straight toolhead move from `from` to `to` (mm). Axes flagged in
    /// `check` must end inside their limits (`OutOfLimits`, nothing sent).
    pub(crate) fn move_toolhead(
        &mut self,
        from: [f64; 3],
        to: [f64; 3],
        feed: f64,
        accel: Option<f64>,
        check: [bool; 3],
    ) -> Result<MoveReport, MachineError> {
        for a in Axis::ALL {
            let i = a.index();
            let c = self.cfg.axis(a);
            if check[i] && !(to[i] >= c.min - 1e-9 && to[i] <= c.max + 1e-9) {
                return Err(MachineError::OutOfLimits {
                    axis: a,
                    value: to[i],
                    min: c.min,
                    max: c.max,
                });
            }
        }
        let d = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
        let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        // Refused here, before anything is sent, where the kinematics
        // cannot reach `to` or the line to it.
        self.check_line(from, to)?;
        let mm = self.motors_for(to, Some(&self.motor_mm()))?;
        // The extruder does not move with the toolhead (its row is zero).
        let targets: Vec<(usize, RawPosition)> = self
            .motors
            .iter()
            .zip(mm)
            .enumerate()
            .filter(|(_, (m, _))| m.e == 0.0)
            .map(|(i, (m, v))| (i, m.target_for(v).1))
            .collect();
        if !dist.is_finite() {
            return Err(MachineError::Refused(format!("bad target {to:?}")));
        }
        if dist < 1e-9 {
            return self.execute(&targets, None, 0.0);
        }
        let u = [d[0] / dist, d[1] / dist, d[2] / dist];
        let (v, a) = self.limits(Some((from, dist)), u, feed, accel);
        let prof = planner::plan(dist, v, a).map_err(MachineError::Refused)?;
        self.execute(&targets, Some(&prof), dist)
    }

    /// Run motor targets with one profile on every device, from one host
    /// start instant. Motors whose whole microstep does not change stay
    /// idle. Refusals (nothing sent) leave the machine as it was; any
    /// failure after the first segment was sent faults the machine.
    pub(crate) fn execute(
        &mut self,
        targets: &[(usize, RawPosition)],
        prof: Option<&Profile>,
        distance: f64,
    ) -> Result<MoveReport, MachineError> {
        // A follower of a joined group moves only with its leader (the
        // group's stream is the leader's); asked to move alone it is
        // refused, before anything is sent.
        for &(i, _) in targets {
            if let Some(f) = self.groups.follow.get(i).copied().flatten()
                && !targets.iter().any(|&(j, _)| j == f.leader)
            {
                return Err(MachineError::Refused(format!(
                    "stepper `{}` is in a joined motor group with `{}`: it moves only with its group",
                    self.motors[i].stepper, self.motors[f.leader].stepper
                )));
            }
        }
        let moving: Vec<(usize, RawPosition)> = targets
            .iter()
            .copied()
            .filter(|&(i, t)| {
                t >> kiseki_motion_eval::FRAC_BITS
                    != self.motors[i].raw >> kiseki_motion_eval::FRAC_BITS
            })
            .collect();
        let Some(prof) = prof.filter(|_| !moving.is_empty()) else {
            return Ok(MoveReport {
                distance: 0.0,
                duration: 0.0,
                start_at: self.clock().now(),
                motors: Vec::new(),
                rounding_bound: 0.0,
                start_uncertainty: Vec::new(),
            });
        };
        let mut r = self.execute_raw(&moving, prof, false)?;
        r.distance = distance;
        Ok(r)
    }

    /// [`Inner::execute`] without the "same microstep" filter (`align`
    /// moves within one microstep).
    fn execute_raw(
        &mut self,
        moving: &[(usize, RawPosition)],
        prof: &Profile,
        align: bool,
    ) -> Result<MoveReport, MachineError> {
        // A joined group's stream is its leader's: followers are left out
        // and take the leader's motion (their derived positions).
        let own: Vec<(usize, RawPosition)> = moving
            .iter()
            .copied()
            .filter(|&(i, _)| !self.is_follower(i))
            .collect();
        let p = match self.prepare(&own, prof, align) {
            Ok(p) => p,
            Err(Ok(lost)) => return Err(self.fault_lost(lost)),
            Err(Err(e)) => return Err(e),
        };
        self.history_move();
        let r = self.run(p, prof);
        self.sync_followers();
        match r {
            Ok(r) => {
                self.history_rest();
                Ok(r)
            }
            Err(lost) => Err(self.fault_lost(lost)),
        }
    }

    /// Everything that can refuse a move, before anything is sent.
    /// `Err(Ok(lost))`: a device problem (fault); `Err(Err(e))`: a refusal.
    fn prepare(
        &mut self,
        moving: &[(usize, RawPosition)],
        prof: &Profile,
        align: bool,
    ) -> Result<Prepared, Result<Lost, MachineError>> {
        let mut devs: Vec<usize> = moving.iter().map(|&(i, _)| self.motors[i].device).collect();
        devs.sort_unstable();
        devs.dedup();
        let mut streams = Vec::new();
        let mut bound = 0.0f64;
        for &(i, target) in moving {
            let m = &self.motors[i];
            let d = &self.devs[m.device];
            let mt = f64::from(d.info.caps.motion_tick_ticks.max(1));
            let f = d.clock.rate.max(1.0) / mt;
            let ph = if align {
                let n = (prof.ta * f).ceil().clamp(1.0, 1000.0) as u32;
                Phases {
                    n1: n,
                    nc: 0,
                    n3: n,
                }
            } else {
                Phases::new(prof, f).map_err(|e| Err(MachineError::Refused(e)))?
            };
            let delta = (target - m.raw) as f64 / ONE as f64;
            let segs = planner::motor_segments(
                delta,
                &ph,
                step_cap(self.step_limit(m.device)),
                self.opts.max_segment_ticks,
            )
            .map_err(|e| {
                Err(MachineError::Refused(format!(
                    "stepper `{}`: {e}",
                    m.stepper
                )))
            })?;
            let mut mirror = Mirror::new(m.raw);
            for s in &segs {
                mirror.push(s).map_err(|e| {
                    Err(MachineError::Refused(format!(
                        "stepper `{}`: {e}",
                        m.stepper
                    )))
                })?;
            }
            if mirror.end_position() >> kiseki_motion_eval::FRAC_BITS
                != target >> kiseki_motion_eval::FRAC_BITS
            {
                return Err(Err(MachineError::Refused(format!(
                    "stepper `{}`: segments end off target (wire rounding)",
                    m.stepper
                ))));
            }
            bound = bound.max(planner::rounding_bound(&segs));
            let depth = usize::from(d.info.caps.queue_depth);
            streams.push(Stream {
                motor: i,
                ticks: ph.total(),
                segs,
                mirror,
                start_tick: 0,
                next: 0,
                free: depth,
                depth,
                last_probe: self.clock().now(),
            });
        }
        for &d in &devs {
            self.ensure_clock(d)
                .map_err(|e| e.map_err(MachineError::Refused))?;
        }
        // The device must stand where the host thinks it is: every moving
        // motor and every follower of a moving leader (it moves with it).
        let mut check: Vec<usize> = moving.iter().map(|&(i, _)| i).collect();
        check.extend(self.followers_of(&check));
        for i in check {
            let p = self.read_position(i).map_err(Ok)?;
            if p.moving || p.position != self.motors[i].raw {
                return Err(Ok(Lost {
                    device: Some(self.motors[i].device),
                    reason: format!(
                        "stepper `{}`: device position {} (moving {}) differs from the host's {}",
                        self.motors[i].stepper, p.position, p.moving, self.motors[i].raw
                    ),
                }));
            }
        }
        Ok(Prepared {
            devs,
            streams,
            bound,
        })
    }

    /// The lead a move needs to send `(device, requests)` before its start:
    /// three times the requests' cost plus 20 ms. A request costs the
    /// measured host time per segment request (`req_cost`, an average
    /// learned from earlier moves), but at least that device's recent
    /// round trip (its clock model's [`kiseki_host::clock::ClockModel::recent_rtt`],
    /// the median of the newest samples, so a link that slowed after
    /// bring-up counts too): the requests are sequential,
    /// each waits for its reply, so a slow up-link (a CAN adapter, a relay
    /// device) costs its round trip per request even before any move has
    /// taught `req_cost` (ksk-6kxy: a 20 ms up-link underran the enable's
    /// first move with the initial 2 ms).
    pub(crate) fn start_lead(&self, requests: impl Iterator<Item = (usize, usize)>) -> Duration {
        let mut need = Duration::ZERO;
        for (d, n) in requests {
            let rtt = self
                .devs
                .get(d)
                .and_then(|dv| dv.clock.recent_rtt())
                .unwrap_or_default();
            let per = self.req_cost.max(rtt);
            need = need.saturating_add(per.saturating_mul(3 * n as u32));
        }
        need + Duration::from_millis(20)
    }

    /// Send one segment of stream `k`; `Ok(false)` if the queue was full.
    fn send_next(&mut self, st: &mut Stream) -> Result<bool, Lost> {
        let (d, motor) = (self.motors[st.motor].device, self.motors[st.motor].index);
        let dn = self.dname(d);
        let lost = |reason: String| Lost {
            device: Some(d),
            reason,
        };
        let k = st.next;
        let w = st.segs[k];
        let last = k + 1 == st.segs.len();
        let c = &mut self.devs[d].client;
        let r = if k == 0 {
            c.request::<StartStream>(&StreamStart {
                motor,
                seq: 0,
                start: st.start_tick,
                end: last,
                segment: w,
            })
        } else {
            let body = EnqueueSegment {
                motor,
                seq: k as u8,
                segment: w,
            };
            if last {
                c.request::<EnqueueEnd>(&body)
            } else {
                c.request::<Enqueue>(&body)
            }
        }
        .map_err(|e| lost(format!("device `{dn}`: {e}")))?;
        match r {
            Ok(a) => {
                st.free = usize::from(a.free);
                st.next += 1;
                Ok(true)
            }
            Err(EnqueueError::QueueFull) => {
                st.free = 0;
                Ok(false)
            }
            Err(e) => Err(lost(format!(
                "device `{dn}`: stepper `{}` segment {k} rejected: {e:?}",
                self.motors[st.motor].stepper
            ))),
        }
    }

    /// Send and supervise the planned streams. Every error is a fault.
    fn run(&mut self, p: Prepared, prof: &Profile) -> Result<MoveReport, Lost> {
        let Prepared {
            devs,
            mut streams,
            bound,
        } = p;
        // Lead: the configured one, or longer when this many requests need
        // it at the measured cost per request.
        let need = self.start_lead(
            streams
                .iter()
                .map(|s| (self.motors[s.motor].device, s.segs.len().min(s.depth))),
        );
        let mut lead = self.opts.lead.max(need);
        let mut start_at;
        let mut tries = 0;
        loop {
            start_at = self.clock().now() + lead;
            for st in streams.iter_mut() {
                let d = &self.devs[self.motors[st.motor].device];
                st.start_tick = d.clock.tick_at(start_at) as u32;
            }
            // Starts first, so a start already in the past is found before
            // any motor can run.
            match self.try_first_start(&mut streams[0]) {
                Ok(true) => break,
                Ok(false) if tries < 3 => {
                    // Nothing runs yet: start later.
                    tries += 1;
                    lead *= 2;
                }
                Ok(false) => {
                    return Err(Lost {
                        device: None,
                        reason: "could not send the move before its start time".into(),
                    });
                }
                Err(l) => return Err(l),
            }
        }
        let t_send = self.clock().now();
        let mut sent = 1usize;
        for st in streams.iter_mut().skip(1) {
            if !self.send_next(st)? {
                return Err(Lost {
                    device: None,
                    reason: "queue full at stream start".into(),
                });
            }
            sent += 1;
        }
        // Fill every queue as far as credit allows.
        for st in streams.iter_mut() {
            while st.next < st.segs.len() && st.free > 0 {
                if !self.send_next(st)? {
                    break;
                }
                sent += 1;
            }
        }
        if self.clock().now() > start_at {
            return Err(Lost {
                device: None,
                reason: "segments reached the devices after the start time".into(),
            });
        }
        // Per request cost (EWMA) for the next lead.
        let per = self.clock().elapsed(t_send) / (sent as u32).max(1);
        self.req_cost = (self.req_cost * 3 + per) / 4;
        let end_at = streams
            .iter()
            .map(|st| {
                let d = &self.devs[self.motors[st.motor].device];
                let mt = f64::from(d.info.caps.motion_tick_ticks.max(1));
                start_at + secs(st.ticks as f64 * mt / d.clock.rate.max(1.0))
            })
            .max()
            .unwrap_or(start_at);
        // Supervise: events, credit, remaining segments, clocks.
        loop {
            if self.abort.load(Ordering::SeqCst) {
                return Err(Lost {
                    device: None,
                    reason: self.abort_reason("aborted"),
                });
            }
            for &d in &devs {
                let name = self.dname(d);
                let c = &mut self.devs[d].client;
                c.pump(Duration::from_millis(1)).map_err(|e| Lost {
                    device: Some(d),
                    reason: format!("device `{name}`: {e}"),
                })?;
                for ev in c.drain_events() {
                    match ev {
                        Event::Fault(f) => {
                            // A lock-out names its cause.
                            let why = lock_out_cause(&f)
                                .map(|w| format!(": {w}"))
                                .unwrap_or_default();
                            return Err(Lost {
                                device: Some(d),
                                reason: format!(
                                    "device `{name}` fault {:?} on {:?}{why}",
                                    f.code, f.source
                                ),
                            });
                        }
                        Event::Credit(cr) => {
                            for st in streams.iter_mut() {
                                let m = &self.motors[st.motor];
                                if m.device == d && m.index == cr.motor {
                                    st.free = usize::from(cr.free);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            for st in streams.iter_mut() {
                if st.next >= st.segs.len() {
                    continue;
                }
                if st.free == 0 && self.clock().elapsed(st.last_probe) > Duration::from_millis(50) {
                    // Credit lost or late: count completions from the
                    // device's stream tick.
                    st.last_probe = self.clock().now();
                    let rep = self.read_position(st.motor)?;
                    let done = st.mirror.completed_at(u64::from(rep.stream_ticks));
                    st.free = st.depth.saturating_sub(st.next.saturating_sub(done));
                }
                while st.next < st.segs.len() && st.free > 0 {
                    if !self.send_next(st)? {
                        break;
                    }
                }
            }
            self.service(&devs)?;
            let all_sent = streams.iter().all(|s| s.next >= s.segs.len());
            if all_sent && self.clock().now() >= end_at {
                break;
            }
        }
        // Every motor idle at exactly the mirror's end.
        let deadline = self.clock().now() + Duration::from_secs(2);
        for st in &streams {
            loop {
                let p = self.read_position(st.motor)?;
                if !p.moving {
                    if p.position != st.mirror.end_position() {
                        return Err(Lost {
                            device: Some(self.motors[st.motor].device),
                            reason: format!(
                                "stepper `{}` stopped at {} instead of {} (stream tick {})",
                                self.motors[st.motor].stepper,
                                p.position,
                                st.mirror.end_position(),
                                p.stream_ticks
                            ),
                        });
                    }
                    self.motors[st.motor].raw = p.position;
                    break;
                }
                if self.clock().now() > deadline {
                    return Err(Lost {
                        device: Some(self.motors[st.motor].device),
                        reason: format!(
                            "stepper `{}` still moving 2 s after the planned end",
                            self.motors[st.motor].stepper
                        ),
                    });
                }
                self.service(&devs)?;
                self.clock().sleep(Duration::from_millis(2));
            }
        }
        for st in &streams {
            let c = &self.devs[self.motors[st.motor].device].clock;
            let start = c.extend_near(st.start_tick, start_at);
            self.history_stream(st.motor, &st.mirror, start, st.ticks);
        }
        Ok(MoveReport {
            distance: prof.distance,
            duration: prof.duration(),
            start_at,
            motors: streams
                .iter()
                .map(|s| {
                    (
                        s.motor,
                        self.motors[s.motor].device,
                        s.start_tick,
                        s.segs.len(),
                        s.ticks,
                    )
                })
                .collect(),
            rounding_bound: bound,
            start_uncertainty: devs
                .iter()
                .map(|&d| (d, self.devs[d].clock.uncertainty(start_at)))
                .collect(),
        })
    }

    /// The first stream's start: `Ok(false)` if its start is already in
    /// the past (nothing runs).
    fn try_first_start(&mut self, st: &mut Stream) -> Result<bool, Lost> {
        let (d, motor) = (self.motors[st.motor].device, self.motors[st.motor].index);
        let dn = self.dname(d);
        let w = st.segs[0];
        let r = self.devs[d]
            .client
            .request::<StartStream>(&StreamStart {
                motor,
                seq: 0,
                start: st.start_tick,
                end: st.segs.len() == 1,
                segment: w,
            })
            .map_err(|e| Lost {
                device: Some(d),
                reason: format!("device `{dn}`: {e}"),
            })?;
        match r {
            Ok(a) => {
                st.free = usize::from(a.free);
                st.next = 1;
                Ok(true)
            }
            Err(EnqueueError::StartInPast) => Ok(false),
            Err(e) => Err(Lost {
                device: Some(d),
                reason: format!(
                    "device `{dn}`: stepper `{}` start rejected: {e:?}",
                    self.motors[st.motor].stepper
                ),
            }),
        }
    }
}

/// How [`Machine::wait_temperature`] decides a heater has arrived.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TempWait {
    /// Within ± this of the target, °C.
    pub tolerance: f64,
    /// Continuously for this long.
    pub window: Duration,
    /// Give up (error, target kept) after this long.
    pub timeout: Duration,
}

impl TempWait {
    /// Defaults (PROPOSED): hotend ±2 °C for 3 s, at most 10 min; bed
    /// and the other bed-like kinds ([`kiseki_config::HeaterKind::bed_like`])
    /// ±1.5 °C for 5 s, at most 30 min.
    pub fn for_heater(bed_like: bool) -> Self {
        if bed_like {
            Self {
                tolerance: 1.5,
                window: Duration::from_secs(5),
                timeout: Duration::from_secs(1800),
            }
        } else {
            Self {
                tolerance: 2.0,
                window: Duration::from_secs(3),
                timeout: Duration::from_secs(600),
            }
        }
    }
}

/// A flush of the motion queue in progress ([`Machine::begin_drain`]),
/// polled by [`Machine::poll_drain`].
#[derive(Debug, Clone)]
pub struct DrainTicket {
    /// The queue's fault generation at the flush and the mark's flag;
    /// `None`: nothing was queued.
    mark: Option<(u64, Arc<AtomicBool>)>,
}

/// What a range wait ([`Machine::wait_temperature_range`]) reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemperatureSource {
    /// A standalone `temperature-sensor`, by name.
    Sensor(String),
    /// A heater's own thermistor, by heater name (whatever its target).
    Heater(String),
}

impl TemperatureSource {
    fn kind(&self) -> &'static str {
        match self {
            Self::Sensor(_) => "sensor",
            Self::Heater(_) => "heater",
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Sensor(n) | Self::Heater(n) => n,
        }
    }
}

/// The longest timeout a range wait accepts.
pub const RANGE_WAIT_MAX: Duration = Duration::from_secs(1800);

/// A range wait reads its source at most this often.
pub const RANGE_WAIT_POLL: Duration = Duration::from_millis(100);

/// A source reading older than this (host time since its device's last
/// report) cannot satisfy a range wait: the `cool` fan's limit
/// ([`crate::peripherals::COOL_STALE_S`]).
const RANGE_WAIT_FRESH: Duration = Duration::from_secs(1);

/// A reading a range wait may use: finite, from a report at most
/// [`RANGE_WAIT_FRESH`] old (`age`: since that report; `None`: none yet).
fn usable_reading(temp: Option<f64>, age: Option<Duration>) -> Option<f64> {
    temp.filter(|t| t.is_finite())
        .filter(|_| age.is_some_and(|a| a <= RANGE_WAIT_FRESH))
}

/// The closed range `minimum ..= maximum` (`None`: no upper bound).
fn in_range(t: f64, minimum: f64, maximum: Option<f64>) -> bool {
    t >= minimum && maximum.is_none_or(|m| t <= m)
}

#[derive(Debug, Clone, Copy)]
enum Resolved {
    Sensor(usize),
    Heater(usize),
}

/// A range wait in progress ([`Machine::begin_temperature_range`]):
/// the resolved source, the range, the deadline and the drain of the work
/// queued before it. Read-only: it never sets a target.
#[derive(Debug, Clone)]
pub struct RangeWait {
    source: TemperatureSource,
    which: Resolved,
    minimum: f64,
    maximum: Option<f64>,
    timeout: Duration,
    start: Instant,
    deadline: Instant,
    drain: DrainTicket,
    drained: bool,
    /// Host-clock moment the poll first saw the drain complete (`None`:
    /// not yet, or nothing was queued at the start): only a reading
    /// stamped at or after it counts.
    drained_at: Option<Instant>,
    last: Option<f64>,
    /// When a poll first saw the abort flag while the drain was still
    /// pending (the drain is given `ABORT_SETTLE` to report its stop).
    abort_seen: Option<Instant>,
    /// The wait ended on the machine abort (the flag was consumed).
    aborted: bool,
    /// The machine is busy while the wait lives (the idle timeout): the
    /// caller drives it with the machine lock free.
    _busy: crate::BusyHold,
}

/// How long an aborted range wait lets its drain settle (the queue stop
/// the abort causes is consumed with the wait) before it ends anyway.
const ABORT_SETTLE: Duration = Duration::from_secs(2);

impl RangeWait {
    /// Whether the wait ended on the machine abort; the poll that saw it
    /// consumed the abort flag and the drain's stop.
    pub fn aborted(&self) -> bool {
        self.aborted
    }

    /// The source waited on.
    pub fn source(&self) -> &TemperatureSource {
        &self.source
    }

    /// The instant the wait fails unless it has succeeded.
    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    /// How long to sleep before the next poll at `now`: one poll period,
    /// never past the deadline.
    pub fn sleep_for(&self, now: Instant) -> Duration {
        RANGE_WAIT_POLL.min(self.deadline.saturating_duration_since(now))
    }

    fn range_text(&self) -> String {
        match self.maximum {
            Some(m) => format!("{} to {} °C", self.minimum, m),
            None => format!("at least {} °C", self.minimum),
        }
    }
}

/// What an output action's set checks besides the machine's own rules
/// ([`Machine::set_temperature_action`], [`Machine::set_fan_action`]).
pub struct ActionCheck<'a> {
    /// Asked under the machine lock, with whether the set raises a
    /// heater's target (a fan: `false`): a reason drops the action. Reads
    /// only atomics (it runs inside the machine lock).
    pub stop: &'a dyn Fn(bool) -> Option<String>,
    /// What runs (a job printing, a command) and the way out, the tail
    /// of the refusal ("while `gcode.run` runs; machine.abort ends it"):
    /// the extrusion-minimum crossing rule applies. `None`: idle or
    /// paused, never refused for it.
    pub crossing: Option<&'a str>,
}

/// The outcome of an output action's set that was not refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionSet {
    /// Set; `changed`: the value differs from the one before.
    Applied {
        /// The target or duty was another value before.
        changed: bool,
    },
    /// Not set: overtaken by a stop (the reason).
    Dropped(String),
}

/// Result of [`Machine::calibrate_heater`].
#[derive(Debug, Clone)]
pub struct Calibration {
    /// Fitted model.
    pub model: kiseki_thermal::model::ThermalModel,
    /// Rate residual, °C/s.
    pub rms: f64,
    /// Duration of the run, s.
    pub seconds: f64,
    /// Samples used.
    pub samples: usize,
    /// The fan it was measured with.
    pub fan: Option<String>,
    /// The config text names `power-fall`: a PTC heater, or one whose
    /// earlier model has a fall that must not stay.
    pub ptc: bool,
    /// The saved data file that holds it, and it is in force; or why it is
    /// neither saved nor in force.
    pub saved: Result<std::path::PathBuf, String>,
}

impl Calibration {
    /// The `control "model"` node of the config that says this.
    pub fn config_text(&self) -> String {
        model_config_text(&self.model, self.fan.as_deref(), self.ptc)
    }
}

/// The `control "model"` node of model `m`, measured with `fan`. Without
/// one it says `fan-loss 0`, so that no loss of an earlier model stays.
fn model_config_text(
    m: &kiseki_thermal::model::ThermalModel,
    fan: Option<&str>,
    ptc: bool,
) -> String {
    let fall = if ptc {
        format!(" power-fall {:.3};", m.power_fall)
    } else {
        String::new()
    };
    format!(
        "control \"model\" {{ gain {:.0}; time-constant {:.0}; dead-time {:.1}; fan-loss {:.2};{fall} ambient {:.0};{} }}",
        m.gain,
        m.time_constant,
        m.dead_time,
        m.fan_loss,
        m.ambient,
        fan.map_or(String::new(), |f| format!(
            " fan {};",
            kiseki_config::quoted(f)
        ))
    )
}

/// Result of [`Machine::calibrate_heater_pid`].
#[derive(Debug, Clone)]
pub struct PidCalibration {
    /// What the relay run measured.
    pub relay: kiseki_thermal::pid::RelayResult,
    /// Duration of the run, s.
    pub seconds: f64,
    /// As [`Calibration::saved`], of the Tyreus-Luyben gains.
    pub saved: Result<std::path::PathBuf, String>,
}

/// The `control "pid"` node of the config with these gains.
pub fn pid_config_text(g: &kiseki_thermal::pid::PidGains) -> String {
    format!(
        "control \"pid\" {{ kp {:.4}; ki {:.6}; kd {:.3}; }}",
        g.kp, g.ki, g.kd
    )
}

impl Machine {
    fn thermal_state(g: &Inner, op: &'static str) -> Result<(), MachineError> {
        match &g.state {
            State::Connected | State::Configured | State::Ready => Ok(()),
            State::Faulted(r) => Err(MachineError::Faulted(r.clone())),
            s => Err(MachineError::State {
                op,
                state: s.clone(),
            }),
        }
    }

    /// Set a heater's target, °C (0 = off). Works in Connected, Configured
    /// and Ready (no motors needed). Refused above the heater's `max-target`.
    pub fn set_temperature(&self, heater: &str, target: f64) -> Result<(), MachineError> {
        self.activity.touch();
        let mut g = lock(&self.inner);
        Self::thermal_state(&g, "set a heater")?;
        let i = g.peripherals.heater(heater)?;
        Self::set_target_now(&mut g, i, target)
    }

    /// The extrusion minimum of the extruder `heater` melts for: `None`
    /// when no extruder uses it or cold extrusion is allowed. The one
    /// lookup shared by the job runner's console rule and the daemon's
    /// output actions.
    pub fn extrusion_minimum(&self, heater: &str) -> Option<f64> {
        // Any toolhead's: a heater belongs to at most one.
        self.cfg.toolheads.iter().find_map(|t| {
            let x = t.extruder.as_ref()?;
            (t.heater.as_deref() == Some(heater) && !x.allow_cold).then_some(x.min_extrude_temp)
        })
    }

    /// An output action's heater target (`heater.set_target`): under one hold
    /// of the machine lock, checked in order, then set at once as
    /// [`Machine::set_temperature`]:
    /// 1. the name and the target's limits;
    /// 2. `check.stop`, given whether this raises the heater's target: a
    ///    `Some` reason drops the action ([`ActionSet::Dropped`]); first
    ///    among the state checks, so an action overtaken by a stop is
    ///    answered as dropped whatever state that stop left;
    /// 3. the thermal state (faulted or shut down refuses);
    /// 4. the calibration guard: a heater a calibration drives is refused;
    /// 5. with `check.crossing` (what runs), a target taken from at or
    ///    above the heater's extrusion minimum to below it is refused.
    pub fn set_temperature_action(
        &self,
        heater: &str,
        target: f64,
        check: &ActionCheck<'_>,
    ) -> Result<ActionSet, MachineError> {
        self.activity.touch();
        let mut g = lock(&self.inner);
        let i = g.peripherals.heater(heater)?;
        g.peripherals.check_target(i, target)?;
        let before = g.peripherals.heaters[i].target;
        if let Some(why) = (check.stop)(target > before) {
            return Ok(ActionSet::Dropped(why));
        }
        Self::thermal_state(&g, "set a heater")?;
        if g.peripherals.calibrating.is_some_and(|(h, _)| h == i) {
            return Err(MachineError::Refused(format!(
                "heater `{heater}` is driven by heater.calibrate (machine.abort ends it)"
            )));
        }
        if let (Some(why), Some(min)) = (check.crossing, self.extrusion_minimum(heater))
            && before >= min
            && target < min
        {
            return Err(MachineError::Refused(format!(
                "heater `{heater}` from {before} °C to {target} °C: below the extrusion minimum ({min} °C) {why}"
            )));
        }
        Self::set_target_now(&mut g, i, target)?;
        Ok(ActionSet::Applied {
            changed: before != target,
        })
    }

    /// An output action's fan duty (`fan.set`): as
    /// [`Machine::set_temperature_action`] (state, name, duty, a fan bound
    /// by a rule, the calibration guard, then `check.stop` with no raise),
    /// then set as [`Machine::set_fan`].
    pub fn set_fan_action(
        &self,
        fan: &str,
        duty: f64,
        check: &ActionCheck<'_>,
    ) -> Result<ActionSet, MachineError> {
        self.activity.touch();
        if !(0.0..=1.0).contains(&duty) {
            return Err(MachineError::Refused(format!(
                "fan duty {duty}: must be 0..1"
            )));
        }
        let mut g = lock(&self.inner);
        let Some(i) = g.peripherals.fans.iter().position(|f| f.cfg.name == fan) else {
            let names: Vec<&str> = g
                .peripherals
                .fans
                .iter()
                .map(|f| f.cfg.name.as_str())
                .collect();
            return Err(MachineError::Refused(format!(
                "no fan `{fan}` (fans: {})",
                names.join(", ")
            )));
        };
        if let Some(why) = (check.stop)(false) {
            return Ok(ActionSet::Dropped(why));
        }
        Self::thermal_state(&g, "set a fan")?;
        if let Some(by) = g.peripherals.fans[i].cfg.bound() {
            return Err(MachineError::Refused(format!(
                "fan `{fan}` is set by its {by} rule, not by hand"
            )));
        }
        if g.peripherals.calibrating.is_some_and(|(_, f)| f == Some(i)) {
            return Err(MachineError::Refused(format!(
                "fan `{fan}` is driven by heater.calibrate (machine.abort ends it)"
            )));
        }
        let f = &mut g.peripherals.fans[i];
        let changed = f.duty != duty;
        f.duty = duty;
        Ok(ActionSet::Applied { changed })
    }

    /// Set heater `i`'s target now under the held lock (the body of
    /// [`Machine::set_temperature`]): limits, re-arm for a target above 0,
    /// zero duty sent at once for 0.
    fn set_target_now(g: &mut Inner, i: usize, target: f64) -> Result<(), MachineError> {
        // A target over the limits is refused before anything is re-armed.
        g.peripherals.check_target(i, target)?;
        if target > 0.0 {
            // Re-arm before setting the target: a re-arm that times out
            // then leaves the heater disarmed and the target untouched,
            // instead of a target on a disarmed heater that the next
            // report faults as "disarmed while heating" (hiding the link
            // error). Audit finding 16.
            let dev = g.peripherals.heaters[i].cfg.output.device;
            let name = g.dname(dev);
            let Inner {
                peripherals, devs, ..
            } = &mut *g;
            peripherals
                .rearm_one(i, devs)
                .map_err(|e| MachineError::Device {
                    device: name,
                    source: e,
                })?;
        }
        g.peripherals.set_target(i, target)?;
        if target == 0.0 {
            // Off now, not at the next report.
            let (dev, idx) = {
                let h = &g.peripherals.heaters[i].cfg.output;
                (h.device, h.index)
            };
            if g.hub.link_failed(dev).is_none() {
                let _ = g.devs[dev].client.set_heater(idx, 0, 0);
            }
        }
        Ok(())
    }

    /// Set a heater's target at PRINT TIME (M104/M140 in a stream): checked
    /// now (name, limits; a disarmed heater is re-armed now, on the command
    /// thread), applied when print time reaches this point of the queue
    /// (`queue_action`). Not Ready (nothing can be queued): at once, as
    /// [`Machine::set_temperature`].
    pub fn queue_temperature(&self, heater: &str, target: f64) -> Result<(), MachineError> {
        let (i, off_gen, token) = {
            let mut g = lock(&self.inner);
            Self::thermal_state(&g, "set a heater")?;
            let i = g.peripherals.heater(heater)?;
            g.peripherals.check_target(i, target)?;
            if g.state != State::Ready {
                drop(g);
                return self.set_temperature(heater, target);
            }
            if target > 0.0 {
                let name = g.dname(g.peripherals.heaters[i].cfg.output.device);
                let Inner {
                    peripherals, devs, ..
                } = &mut *g;
                peripherals
                    .rearm_one(i, devs)
                    .map_err(|e| MachineError::Device {
                        device: name,
                        source: e,
                    })?;
            }
            // The off generation under the same lock as the checks: an
            // all-off after this point drops the target (below). The
            // token marks the target as queued until the action has run
            // or is dropped (the queue-time cold-extrusion rule leaves a
            // move queued behind it to commit time).
            (i, g.peripherals.off_gen, g.peripherals.queued_target(i))
        };
        self.queue_action(
            Duration::ZERO,
            Box::new(move |ctx| {
                // `token` is dropped after the target is applied (or with
                // the action, unrun).
                match ctx.peripherals.as_deref_mut() {
                    // Queued before an all-off ([`Machine::turn_off_heaters`]):
                    // dropped, not an error (it must not reheat).
                    Some(th) if th.off_gen != off_gen => Ok(()),
                    // Queued before the end of a calibration of this
                    // heater, which leaves it off: dropped as well.
                    Some(th) if !th.heaters[i].queued.counts(&token) => Ok(()),
                    Some(th) => th.apply_target(i, target, ctx.devices),
                    None => Err("no thermal state".into()),
                }
            }),
        )
    }

    /// Set a fan at PRINT TIME (M106/M107 in a stream), duty 0..1: checked
    /// now, applied when print time reaches this point of the queue. Not
    /// Ready: at once, as [`Machine::set_fan`].
    pub fn queue_fan(&self, fan: &str, duty: f64) -> Result<(), MachineError> {
        let i = {
            let g = lock(&self.inner);
            Self::thermal_state(&g, "set a fan")?;
            let i = g.peripherals.fans.iter().position(|f| f.cfg.name == fan);
            match i {
                Some(i)
                    if g.state == State::Ready
                        && (0.0..=1.0).contains(&duty)
                        && g.peripherals.fans[i].cfg.bound().is_none() =>
                {
                    i
                }
                _ => {
                    drop(g);
                    return self.set_fan(fan, duty);
                }
            }
        };
        self.queue_action(
            Duration::ZERO,
            Box::new(move |ctx| match ctx.peripherals.as_deref_mut() {
                Some(th) => th.apply_fan(i, duty, ctx.devices),
                None => Err("no thermal state".into()),
            }),
        )
    }

    /// Test observation (`sim` feature): what was recorded since the last
    /// call, and record every heater report from now on while `on`.
    /// Recording changes nothing the machine does.
    #[cfg(feature = "sim")]
    pub fn sim_heater_report_trace(&self, on: bool) -> Vec<crate::sim::HeaterReportTrace> {
        let p = &mut lock(&self.inner).peripherals;
        let was = p.report_trace.take().unwrap_or_default();
        p.report_trace = on.then(Vec::new);
        was
    }

    /// Every heater's state.
    pub fn temperatures(&self) -> Vec<crate::HeaterStatus> {
        lock(&self.inner).peripherals.status()
    }

    /// Start a run window for the heater hold summary (a batch or a job
    /// starts): readings from before it never count.
    pub fn start_heater_window(&self) {
        lock(&self.inner).peripherals.start_window();
    }

    /// Every heater over the run window ([`Self::start_heater_window`]).
    pub fn heater_window(&self) -> Vec<crate::HeaterRun> {
        lock(&self.inner).peripherals.window()
    }

    /// Every LED's state (`led` nodes).
    pub fn leds(&self) -> Vec<crate::LedStatus> {
        lock(&self.inner).peripherals.led_status()
    }

    /// Set an LED's brightness, 0..1 (0 = off, 1 = on), now. Works in
    /// every state but Shutdown, Faulted included (a light is no hazard,
    /// and it is useful when looking at a faulted printer).
    pub fn set_led(&self, led: &str, brightness: f64) -> Result<(), MachineError> {
        self.activity.touch();
        if !(0.0..=1.0).contains(&brightness) {
            return Err(MachineError::Refused(format!(
                "led brightness {brightness}: must be 0..1"
            )));
        }
        let mut g = lock(&self.inner);
        if g.state == State::Shutdown {
            return Err(MachineError::State {
                op: "set an led",
                state: g.state.clone(),
            });
        }
        let i = g.peripherals.led(led)?;
        let Inner {
            peripherals, devs, ..
        } = &mut *g;
        peripherals
            .apply_led(i, brightness, devs)
            .map_err(MachineError::Refused)
    }

    /// Set an LED at PRINT TIME (`SET_LED` in a stream): checked now,
    /// applied when print time reaches this point of the queue. Not
    /// Ready: at once, as [`Machine::set_led`].
    pub fn queue_led(&self, led: &str, brightness: f64) -> Result<(), MachineError> {
        let i = {
            let g = lock(&self.inner);
            match g.peripherals.led(led) {
                Ok(i) if g.state == State::Ready && (0.0..=1.0).contains(&brightness) => i,
                _ => {
                    drop(g);
                    return self.set_led(led, brightness);
                }
            }
        };
        self.queue_action(
            Duration::ZERO,
            Box::new(move |ctx| match ctx.peripherals.as_deref_mut() {
                Some(th) => th.apply_led(i, brightness, ctx.devices),
                None => Err("no thermal state".into()),
            }),
        )
    }

    /// Every addressable LED chain's state (`neopixel` nodes).
    pub fn neopixels(&self) -> Vec<crate::NeopixelStatus> {
        lock(&self.inner)
            .peripherals
            .pixels
            .iter()
            .map(|p| p.status())
            .collect()
    }

    fn pixel_index(
        peripherals: &crate::peripherals::Peripherals,
        name: &str,
    ) -> Result<usize, MachineError> {
        peripherals
            .pixels
            .iter()
            .position(|p| p.cfg.name == name)
            .ok_or_else(|| {
                MachineError::Refused(format!(
                    "no neopixel `{name}` (neopixels: {})",
                    peripherals
                        .pixels
                        .iter()
                        .map(|p| p.cfg.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            })
    }

    /// Set LEDs of a neopixel chain to `rgbw` (`[r, g, b, w]` 0..1; w must
    /// be 0 on a chain without a white channel), now; the chain changes
    /// in one step. Works in every state but Shutdown, as
    /// [`Machine::set_led`].
    pub fn set_neopixel(
        &self,
        name: &str,
        range: crate::PixelRange,
        rgbw: [f64; 4],
    ) -> Result<(), MachineError> {
        self.activity.touch();
        let mut g = lock(&self.inner);
        if g.state == State::Shutdown {
            return Err(MachineError::State {
                op: "set a neopixel",
                state: g.state.clone(),
            });
        }
        let i = Self::pixel_index(&g.peripherals, name)?;
        let Inner {
            peripherals, devs, ..
        } = &mut *g;
        peripherals.pixels[i].check(range, rgbw)?;
        peripherals.pixels[i]
            .set(range, rgbw, devs)
            .map_err(MachineError::Refused)
    }

    /// [`Machine::set_neopixel`] at PRINT TIME (`SET_LED` in a stream):
    /// checked now, applied when print time reaches this point of the
    /// queue, as [`Machine::queue_led`]. Not Ready: at once.
    pub fn queue_neopixel(
        &self,
        name: &str,
        range: crate::PixelRange,
        rgbw: [f64; 4],
    ) -> Result<(), MachineError> {
        let i = {
            let g = lock(&self.inner);
            let i = Self::pixel_index(&g.peripherals, name)?;
            g.peripherals.pixels[i].check(range, rgbw)?;
            if g.state != State::Ready {
                drop(g);
                return self.set_neopixel(name, range, rgbw);
            }
            i
        };
        self.queue_action(
            Duration::ZERO,
            Box::new(move |ctx| match ctx.peripherals.as_deref_mut() {
                Some(th) => match th.pixels.get_mut(i) {
                    Some(p) => p.set(range, rgbw, ctx.devices),
                    None => Err("no such neopixel".into()),
                },
                None => Err("no thermal state".into()),
            }),
        )
    }

    /// Every temperature sensor's state (`temperature-sensor` nodes).
    pub fn sensors(&self) -> Vec<crate::SensorStatus> {
        lock(&self.inner).peripherals.sensor_status()
    }

    /// Thermal warnings raised since the last call (a temperature sensor
    /// failing or returning, a `cool` fan going to its fault duty, a heater
    /// holding with a duty somewhat off its calibrated model): not faults;
    /// show them to the user.
    pub fn take_thermal_warnings(&self) -> Vec<String> {
        lock(&self.inner).peripherals.take_warnings()
    }

    /// [`Machine::take_thermal_warnings`] without waiting for the machine
    /// lock: `None` when it is held (the warnings stay for the next call).
    pub fn try_take_thermal_warnings(&self) -> Option<Vec<String>> {
        Some(self.inner.try_lock()?.peripherals.take_warnings())
    }

    /// Every fan's state.
    pub fn fans(&self) -> Vec<crate::FanStatus> {
        lock(&self.inner).peripherals.fan_status()
    }

    /// Set a fan, duty 0..1 (scaled by its `max-power`). A heater-linked
    /// fan runs at least at its `on-duty` while its heater is hot: the
    /// higher of that and what is set.
    pub fn set_fan(&self, fan: &str, duty: f64) -> Result<(), MachineError> {
        self.activity.touch();
        if !(0.0..=1.0).contains(&duty) {
            return Err(MachineError::Refused(format!(
                "fan duty {duty}: must be 0..1"
            )));
        }
        let mut g = lock(&self.inner);
        Self::thermal_state(&g, "set a fan")?;
        let names: Vec<String> = g
            .peripherals
            .fans
            .iter()
            .map(|f| f.cfg.name.clone())
            .collect();
        let f = g
            .peripherals
            .fans
            .iter_mut()
            .find(|f| f.cfg.name == fan)
            .ok_or_else(|| {
                MachineError::Refused(format!("no fan `{fan}` (fans: {})", names.join(", ")))
            })?;
        if let Some(by) = f.cfg.bound() {
            return Err(MachineError::Refused(format!(
                "fan `{fan}` is set by its {by} rule, not by hand"
            )));
        }
        f.duty = duty;
        Ok(())
    }

    /// Whether `heater` is hot enough to extrude (`min-extrude-temp`;
    /// heaters without one: always false). For the extruder work.
    pub fn can_extrude(&self, heater: &str) -> Result<bool, MachineError> {
        let g = lock(&self.inner);
        let i = g.peripherals.heater(heater)?;
        let h = &g.peripherals.heaters[i];
        Ok(match (h.cfg.min_extrude_temp, h.temp) {
            (Some(min), Some(t)) => t >= min,
            _ => false,
        })
    }

    /// Thermal warnings found at bring-up (print them).
    pub fn thermal_notices(&self) -> Vec<String> {
        lock(&self.inner).peripherals.notices.clone()
    }

    /// The heater that G-code addresses as the tool (M104/M109 without
    /// `T`): the active toolhead's `heater`, whatever its name (user
    /// decision 2026-12-19).
    pub fn tool_heater(&self) -> Option<String> {
        self.active_toolhead().and_then(|t| t.heater.clone())
    }

    /// The active toolhead (`docs/host-architecture.md`, "The active
    /// toolhead"): its extruder is the E axis, its heater the tool heater.
    /// `None` without a toolhead in the config. Until tool changing
    /// exists it is the one toolhead.
    pub fn active_toolhead(&self) -> Option<&kiseki_config::ToolheadConfig> {
        let i = lock(&self.inner).toolheads.active()?;
        self.cfg.toolheads.get(i)
    }

    /// The run-time state of toolhead `toolhead`'s extruder (an index into
    /// the config's `toolheads`): its pressure advance. `None` for no
    /// such toolhead or one without an extruder.
    pub fn extruder_state(&self, toolhead: usize) -> Option<crate::ExtruderState> {
        lock(&self.inner).toolheads.extruder(toolhead)
    }

    /// The heater G-code addresses as the bed (M140/M190): the one of
    /// kind `bed` (at most one; config check), whatever its name (user
    /// decision 2026-12-14, K-792).
    pub fn bed_heater(&self) -> Option<String> {
        self.cfg
            .heaters
            .iter()
            .find(|h| h.kind == kiseki_config::HeaterKind::Bed)
            .map(|h| h.name.clone())
    }

    /// Wait until `heater` is within `w.tolerance` of its target for
    /// `w.window` (heating or cooling). Errors on a machine fault, an
    /// abort (no fault: every heater target set to 0, the machine stays
    /// Ready; user decision 2026-11-27), a target of 0
    /// or the timeout (that heater turned off). Returns the
    /// seconds waited. Does not hold the machine: the background service
    /// keeps controlling meanwhile.
    pub fn wait_temperature(&self, heater: &str, w: TempWait) -> Result<f64, MachineError> {
        // Busy by itself (the idle timeout): it may run with the machine
        // lock free, and a caller need not hold the machine busy.
        let _busy = self.hold_busy();
        let clk = self.clock.clone();
        let t0 = clk.now();
        clear_abort(&self.abort, &self.halt_gate);
        let mut inside: Option<Instant> = None;
        loop {
            {
                let g = lock(&self.inner);
                Self::thermal_state(&g, "wait for a heater")?;
                let i = g.peripherals.heater(heater)?;
                let h = &g.peripherals.heaters[i];
                if h.target <= 0.0 {
                    return Err(MachineError::Thermal(format!(
                        "heater `{heater}` has no target to wait for"
                    )));
                }
                let ok = h.temp.is_some_and(|t| (t - h.target).abs() <= w.tolerance);
                if ok {
                    let s = *inside.get_or_insert(clk.now());
                    if clk.elapsed(s) >= w.window {
                        return Ok(clk.elapsed(t0).as_secs_f64());
                    }
                } else {
                    inside = None;
                }
                if clk.elapsed(t0) >= w.timeout {
                    let msg = format!(
                        "heater `{heater}` did not reach {:.1} °C ± {} within {:?} (now {}); heater turned off",
                        h.target,
                        w.tolerance,
                        w.timeout,
                        h.temp.map_or("no reading".into(), |t| format!("{t:.1} °C"))
                    );
                    drop(g);
                    // Not reachable: nothing waits for it any more (an
                    // unattended job stops here). PROPOSED.
                    let _ = self.set_temperature(heater, 0.0);
                    return Err(MachineError::Thermal(msg));
                }
            }
            if self.abort.load(Ordering::SeqCst) {
                clear_abort(&self.abort, &self.halt_gate);
                // User decision 2026-11-27: an abort during a heat wait is
                // not a fault: the wait ends, every heater target goes to
                // 0, the machine stays Ready.
                lock(&self.inner).heaters_off();
                return Err(MachineError::Thermal(format!(
                    "wait for heater `{heater}` aborted; every heater turned off"
                )));
            }
            clk.sleep(Duration::from_millis(100));
        }
    }

    /// Every heater off now (TURN_OFF_HEATERS): every target 0, manual
    /// drive and controller state reset, zero duty sent to every heater
    /// whose link has not failed, even after an earlier send failed; queued
    /// targets from before are dropped when they come due (the off
    /// generation). Fans are untouched. Idempotent; with no heaters it
    /// succeeds. The pass runs in every state; outside Connected,
    /// Configured and Ready the state is the error. The heaters whose zero
    /// duty was not sent are the error (`Thermal`). Success is not a
    /// physical acknowledgement: the device's duty deadline is the
    /// backstop for a lost message.
    pub fn turn_off_heaters(&self) -> Result<(), MachineError> {
        self.activity.touch();
        let mut g = lock(&self.inner);
        let errs = g.heaters_off_checked();
        Self::thermal_state(&g, "turn off heaters")?;
        if errs.is_empty() {
            Ok(())
        } else {
            Err(MachineError::Thermal(format!(
                "every heater target set to 0; zero duty not sent to: {}",
                errs.join("; ")
            )))
        }
    }

    /// Wait until `source` reads inside the closed range `minimum ..=
    /// maximum` (`None`: no upper bound), at most `timeout` (0 < timeout <=
    /// [`RANGE_WAIT_MAX`]). Read-only: no target is set, nothing re-armed.
    /// The wait starts after the work queued before it (its drain counts in
    /// `timeout`). Returns the seconds waited. Errors: the range or timeout
    /// is invalid, no such source of that kind, a sensor fault, a machine
    /// fault or stop, the timeout. An abort ([`Machine::abort`]) ends it as
    /// it ends a heat wait: every heater off, the flag cleared, an error.
    /// See [`Machine::poll_temperature_range`].
    pub fn wait_temperature_range(
        &self,
        source: TemperatureSource,
        minimum: f64,
        maximum: Option<f64>,
        timeout: Duration,
    ) -> Result<f64, MachineError> {
        let clk = self.clock.clone();
        let mut w = self.begin_temperature_range(source, minimum, maximum, timeout)?;
        loop {
            match self.poll_temperature_range(&mut w) {
                Ok(Some(s)) => return Ok(s),
                Ok(None) => {}
                Err(e) => {
                    if w.aborted() {
                        lock(&self.inner).heaters_off();
                        return Err(MachineError::Thermal(format!(
                            "wait for {} `{}` aborted; every heater turned off",
                            w.source.kind(),
                            w.source.name()
                        )));
                    }
                    return Err(e);
                }
            }
            clk.sleep(w.sleep_for(clk.now()));
        }
    }

    /// Start a range wait without blocking (the interpreter and the job
    /// runner drive it with [`Machine::poll_temperature_range`]): check the
    /// range and timeout, resolve the source by name in its own kind only,
    /// start the deadline and flush the queue ([`Machine::begin_drain`]).
    pub fn begin_temperature_range(
        &self,
        source: TemperatureSource,
        minimum: f64,
        maximum: Option<f64>,
        timeout: Duration,
    ) -> Result<RangeWait, MachineError> {
        if !minimum.is_finite() || maximum.is_some_and(|m| !m.is_finite()) {
            return Err(MachineError::Refused(
                "temperature range: bounds must be finite numbers".into(),
            ));
        }
        if let Some(m) = maximum
            && minimum > m
        {
            return Err(MachineError::Refused(format!(
                "temperature range: minimum {minimum} °C is above maximum {m} °C"
            )));
        }
        if timeout.is_zero() || timeout > RANGE_WAIT_MAX {
            return Err(MachineError::Refused(format!(
                "temperature wait timeout {timeout:?}: must be above 0 and at most {} s",
                RANGE_WAIT_MAX.as_secs()
            )));
        }
        let which = {
            let g = lock(&self.inner);
            Self::thermal_state(&g, "wait for a temperature")?;
            match &source {
                TemperatureSource::Sensor(n) => Resolved::Sensor(g.peripherals.sensor(n)?),
                TemperatureSource::Heater(n) => Resolved::Heater(g.peripherals.heater(n)?),
            }
        };
        let busy = self.hold_busy();
        let start = self.clock.now();
        let drain = self.begin_drain()?;
        Ok(RangeWait {
            source,
            which,
            minimum,
            maximum,
            timeout,
            start,
            deadline: start + timeout,
            drain,
            drained: false,
            drained_at: None,
            last: None,
            abort_seen: None,
            aborted: false,
            _busy: busy,
        })
    }

    /// One poll of a range wait; never blocks (call at most every
    /// [`RANGE_WAIT_POLL`], sleeping outside any lock:
    /// [`RangeWait::sleep_for`]). `Ok(Some(s))`: the source reads inside
    /// the range (`s` seconds since the start); `Ok(None)`: not yet. In
    /// order: a stop or fault (the abort flag: the drain is first given up to
    /// 2 s to report the stop the abort causes, then the flag
    /// and that stop are consumed and the wait ends; the
    /// machine state; a pending thermal alarm; the source device's failed
    /// link; a diagnosed sensor fault; the drain's stop or fault), then the
    /// deadline, then the reading. Only a finite reading from a report
    /// newer than 1 s counts; when work was queued at the start, only one
    /// stamped at or after the poll that saw the drain complete (with
    /// nothing queued, the current reading counts at once); none yet is
    /// no error.
    pub fn poll_temperature_range(&self, w: &mut RangeWait) -> Result<Option<f64>, MachineError> {
        let now = self.clock.now();
        let (kind, name) = (w.source.kind(), w.source.name().to_string());
        if self.abort.load(Ordering::SeqCst) {
            // Let the drain settle first: the abort stops queued motion
            // (a dwell ends with a queue stop, a move faults), and that
            // stop is consumed here, as `wait_idle` consumes it, so no
            // later drain inherits it (review finding 2). Bounded: after
            // ABORT_SETTLE the wait ends regardless.
            let mut settled = true;
            if !w.drained {
                // Ok(true) or an error (the stop, now consumed): settled.
                if let Ok(false) = self.poll_drain(&w.drain) {
                    let seen = *w.abort_seen.get_or_insert(now);
                    if now.saturating_duration_since(seen) < ABORT_SETTLE {
                        return Ok(None);
                    }
                    // The drain has not reported its stop: the motion
                    // thread has not stepped since the abort. Leave the
                    // flag raised so it and the owning boundary (console
                    // line end, macro check) still see the abort and the
                    // queued motion is stopped, not dropped.
                    settled = false;
                }
                w.drained = true;
            }
            // The abort was meant for this wait: consumed as the heat wait
            // consumes it, after it has acted (review finding 1), unless
            // the drain never settled (above). Never cleared while a halt
            // is pending.
            if settled {
                clear_abort(&self.abort, &self.halt_gate);
            }
            w.aborted = true;
            return Err(MachineError::Thermal(format!(
                "wait for {kind} `{name}` aborted"
            )));
        }
        let reading = {
            let g = lock(&self.inner);
            Self::thermal_state(&g, "wait for a temperature")?;
            if let Some(a) = &g.peripherals.alarm {
                return Err(MachineError::Thermal(a.clone()));
            }
            let (dev, temp, seen) = match w.which {
                Resolved::Heater(i) => {
                    let h = &g.peripherals.heaters[i];
                    (h.cfg.sensor.device, h.temp, h.seen)
                }
                Resolved::Sensor(i) => {
                    let t = &g.peripherals.sensors[i];
                    if let Some(f) = &t.fault {
                        return Err(MachineError::Thermal(format!(
                            "temperature-sensor `{name}`: {f}"
                        )));
                    }
                    (t.cfg.sensor.device, t.temp, t.seen)
                }
            };
            if let Some(e) = g.hub.link_failed(dev) {
                return Err(MachineError::Thermal(format!(
                    "{kind} `{name}`: device `{}` lost: {e}",
                    g.dname(dev)
                )));
            }
            (
                usable_reading(temp, seen.map(|s| now.saturating_duration_since(s))),
                seen,
            )
        };
        let (reading, seen) = reading;
        if !w.drained {
            w.drained = self.poll_drain(&w.drain)?;
            // Work was queued: a report from before the drain finished
            // (the last move or dwell still running) must not count.
            // Read the clock again: `now` is from before the drain was
            // seen to complete.
            if w.drained && w.drain.mark.is_some() {
                w.drained_at = Some(self.clock.now());
            }
        }
        if reading.is_some() {
            w.last = reading;
        }
        if now >= w.deadline {
            return Err(MachineError::Thermal(format!(
                "{kind} `{name}` did not read {} within {} s ({})",
                w.range_text(),
                w.timeout.as_secs_f64(),
                w.last
                    .map_or("no valid reading".into(), |t| format!("last {t:.1} °C"))
            )));
        }
        let after = w.drained_at.is_none_or(|d| seen.is_some_and(|s| s >= d));
        let inside = after && reading.is_some_and(|t| in_range(t, w.minimum, w.maximum));
        Ok((w.drained && inside).then(|| now.saturating_duration_since(w.start).as_secs_f64()))
    }

    /// Identify `heater`'s thermal model (docs/thermal.md, "Calibration"):
    /// from a cold, steady heater, full power to 60 % of the way to
    /// `target`, then hold that level, the same with `fan` at full (if
    /// given) and again without it, and then `target`, each until the duty
    /// is steady
    /// ([`kiseki_thermal::tune::ModelTune`]). The device safety rules and
    /// the host monitor's rules that need no model stay active throughout.
    /// Leaves the heater off and `fan` at the duty it had before. A `fan`
    /// set by a rule (`with-motors`, `cool`) or linked to a heater is
    /// refused. A run that does not settle, or whose duties do not fit
    /// together, is an error.
    ///
    /// The result is saved in the saved data and in force when this
    /// returns ([`Calibration::saved`]). Whether it can be saved is checked
    /// before anything heats. A run that ends early saves and changes
    /// nothing; one stopped after its last reading may still be saved.
    ///
    /// [`Machine::abort`] ends it (no fault: the heater is left off and
    /// the machine keeps its state, as for an aborted heat wait); a halt
    /// or fault ends it through the fault path (every heater off).
    pub fn calibrate_heater(
        &self,
        heater: &str,
        target: f64,
        fan: Option<&str>,
    ) -> Result<Calibration, MachineError> {
        self.calibrate_heater_with(heater, target, fan, &mut |_| {}, &|| false)
    }

    /// [`Machine::calibrate_heater`], telling `progress` each phase as it
    /// starts (one line of text); `stop` is asked every 250 ms with the
    /// abort flag and ends it the same way (a caller's own abort mark,
    /// which an abort asked just before the start cannot be cleared from).
    pub fn calibrate_heater_with(
        &self,
        heater: &str,
        target: f64,
        fan: Option<&str>,
        progress: &mut dyn FnMut(&str),
        stop: &dyn Fn() -> bool,
    ) -> Result<Calibration, MachineError> {
        // Busy by itself (the idle timeout): it may run with the machine
        // lock free, and a caller need not hold the machine busy.
        let _busy = self.hold_busy();
        // Any model the config takes: this one stands for the result.
        let any = kiseki_thermal::model::ThermalModel {
            gain: 300.0,
            time_constant: 200.0,
            dead_time: 0.0,
            fan_loss: 0.0,
            power_fall: 0.0,
            ambient: 22.0,
        };
        let ptc = lock(&self.inner).peripherals.heaters.iter().any(|h| {
            h.cfg.name == heater
                && (h.cfg.ptc
                    || matches!(h.cfg.control, kiseki_config::ControlConfig::Model { power_fall, .. } if power_fall > 0.0))
        });
        // A `power-fall` in the config's own file shows through a text that
        // leaves it out: such a text would be refused.
        let ptc = ptc || {
            let cfg = self.config();
            let takes = |ptc| {
                cfg.with_saved_control(heater, &model_config_text(&any, fan, ptc), fan)
                    .is_ok()
            };
            !takes(false) && takes(true)
        };
        self.calibration_check(heater, target, fan, &model_config_text(&any, fan, ptc))?;
        let (i, fan_before) = self.calibration_begin(heater, target, fan)?;
        let r = self.calibrate_run(i, target, fan, progress, stop);
        self.calibration_end(i, fan, fan_before);
        let out = r.and_then(|(fit, samples, seconds)| {
            self.calibration_reading(i, stop)?;
            Ok(Calibration {
                model: fit.model,
                rms: fit.rms,
                seconds,
                samples,
                fan: fan.map(String::from),
                ptc,
                saved: self.save_control(i, heater, &model_config_text(&fit.model, fan, ptc), fan),
            })
        });
        self.calibration_release();
        out
    }

    /// Measure `heater` for PID control (docs/thermal.md, "Calibration
    /// (PID)"): full power below `target`, off above it, until the
    /// oscillation is even. May start warm. Leaves the heater off. The
    /// safety rules stay active, and it ends early, as for
    /// [`Machine::calibrate_heater_with`].
    pub fn calibrate_heater_pid(
        &self,
        heater: &str,
        target: f64,
        progress: &mut dyn FnMut(&str),
        stop: &dyn Fn() -> bool,
    ) -> Result<PidCalibration, MachineError> {
        let _busy = self.hold_busy();
        // Any gains the config takes: these stand for the result.
        let any = pid_config_text(&kiseki_thermal::pid::PidGains {
            kp: 1.0,
            ki: 0.01,
            kd: 1.0,
        });
        self.calibration_check(heater, target, None, &any)?;
        let (i, _) = self.calibration_begin(heater, target, None)?;
        let r = self.calibrate_pid_run(i, target, progress, stop);
        self.calibration_end(i, None, None);
        let out = r.and_then(|(relay, seconds)| {
            self.calibration_reading(i, stop)?;
            Ok(PidCalibration {
                relay,
                seconds,
                saved: self.save_control(i, heater, &pid_config_text(&relay.tyreus_luyben()), None),
            })
        });
        self.calibration_release();
        out
    }

    /// Save `gains` as `heater`'s `control "pid"` and run them from now on:
    /// the saved data file. The heater must be off, and not in a
    /// calibration. On an error nothing has changed.
    pub fn save_heater_pid(
        &self,
        heater: &str,
        gains: &kiseki_thermal::pid::PidGains,
    ) -> Result<std::path::PathBuf, MachineError> {
        let i = {
            let mut g = lock(&self.inner);
            Self::thermal_state(&g, "change a heater's control")?;
            let i = g.peripherals.heater(heater)?;
            if g.peripherals.calibrating.is_some() {
                return Err(MachineError::Refused(
                    "a heater calibration is running".into(),
                ));
            }
            let h = &g.peripherals.heaters[i];
            if h.target > 0.0 || h.queued.any() {
                return Err(MachineError::Refused(format!(
                    "heater `{heater}` is on: turn it off first"
                )));
            }
            // Nobody sets a target until the new control is in force.
            g.peripherals.calibrating = Some((i, None));
            i
        };
        let r = self.save_control(i, heater, &pid_config_text(gains), None);
        self.calibration_release();
        r.map_err(|e| MachineError::Refused(format!("the gains were not saved: {e}")))
    }

    /// Save `text` (a `control` node, `fan` the fan it names) as heater
    /// `i`'s control and put it in force: the file. What runs then is what
    /// the config with the saved data in it loads, so what the next start
    /// runs; one the config refuses is neither saved nor used, and nor is
    /// one that could not be written. The heater is reserved (`calibrating`)
    /// and off.
    fn save_control(
        &self,
        i: usize,
        heater: &str,
        text: &str,
        fan: Option<&str>,
    ) -> Result<std::path::PathBuf, String> {
        // The files are read and written with the machine lock free.
        let (control, edit) = self.config().with_saved_control(heater, text, fan)?;
        edit.write()?;
        let mut g = lock(&self.inner);
        self.change_config(&mut g, |c| {
            if let Some(h) = c.heaters.iter_mut().find(|h| h.name == heater) {
                h.control = control.clone();
            }
        });
        let cfg = g.cfg.clone();
        g.peripherals.heaters[i].set_control(control, &cfg);
        Ok(edit.path)
    }

    /// Everything a calibration can be refused for, before it changes
    /// anything: its heater, target and fan, and whether a result (`any`
    /// stands for it) can be saved and would be in force.
    fn calibration_check(
        &self,
        heater: &str,
        target: f64,
        fan: Option<&str>,
        any: &str,
    ) -> Result<(), MachineError> {
        {
            let g = lock(&self.inner);
            Self::thermal_state(&g, "calibrate a heater")?;
            Self::calibration_params(&g, heater, target, fan)?;
        }
        let cfg = self.config();
        kiseki_config::saved_data::check_writable(&cfg.saved_data)
            .and_then(|()| cfg.with_saved_control(heater, any, fan).map(|_| ()))
            .map_err(|e| {
                MachineError::Refused(format!("the calibration's result cannot be saved: {e}"))
            })
    }

    /// Take a calibration's heater and fan (output actions on them are
    /// refused until [`Self::calibration_release`]): the heater's index and
    /// the fan's duty before.
    fn calibration_begin(
        &self,
        heater: &str,
        target: f64,
        fan: Option<&str>,
    ) -> Result<(usize, Option<f64>), MachineError> {
        let mut g = lock(&self.inner);
        Self::thermal_state(&g, "calibrate a heater")?;
        // A pending halt refuses the start; an abort asked before this
        // point belongs to an earlier operation (impl, as `begin_op`).
        g.begin_op()?;
        let i = Self::calibration_params(&g, heater, target, fan)?;
        g.peripherals.set_target(i, 0.0)?;
        // The fan's duty before, restored afterwards.
        let before = fan.and_then(|f| {
            g.peripherals
                .fans
                .iter()
                .find(|x| x.cfg.name == f)
                .map(|x| x.duty)
        });
        // From here to the release the heater and the fan are the
        // calibration's: an output action on either is refused
        // (marked under this lock, whichever thread gets it next).
        let fi = fan.and_then(|f| g.peripherals.fans.iter().position(|x| x.cfg.name == f));
        g.peripherals.calibrating = Some((i, fi));
        Ok((i, before))
    }

    /// Check a calibration's heater, target and fan: the heater's index.
    fn calibration_params(
        g: &Inner,
        heater: &str,
        target: f64,
        fan: Option<&str>,
    ) -> Result<usize, MachineError> {
        let i = g.peripherals.heater(heater)?;
        let max = g.peripherals.heaters[i].cfg.max_target;
        if !(target > 0.0 && target <= max) {
            return Err(MachineError::Refused(format!(
                "calibration target {target} °C: must be in 0..={max}"
            )));
        }
        if let Some(f) = fan
            && !g.peripherals.fans.iter().any(|x| x.cfg.name == f)
        {
            return Err(MachineError::Refused(format!("no fan `{f}`")));
        }
        if let Some(f) = fan
            && let Some(by) = g
                .peripherals
                .fans
                .iter()
                .find(|x| x.cfg.name == f)
                .and_then(|x| x.cfg.bound())
        {
            // Its rule would overwrite the calibration's duty.
            return Err(MachineError::Refused(format!(
                "fan `{f}` is set by its {by} rule; calibrate with a manual fan"
            )));
        }
        if let Some(f) = fan
            && let Some((h, _)) = g
                .peripherals
                .fans
                .iter()
                .find(|x| x.cfg.name == f)
                .and_then(|x| x.cfg.heater.as_ref())
        {
            // Forced full while its heater is hot: the fan-off phase
            // of the fit would not be off (review finding 10).
            return Err(MachineError::Refused(format!(
                "fan `{f}` is linked to heater `{h}` (full power while it is hot); calibrate with a manual fan"
            )));
        }
        Ok(i)
    }

    /// The heater and the fan taken by [`Self::calibration_begin`] are
    /// anyone's again.
    fn calibration_release(&self) {
        lock(&self.inner).peripherals.calibrating = None;
    }

    /// The heater off, whatever target was set or queued until now; `fan`
    /// back at its duty before. Both stay taken.
    fn calibration_end(&self, i: usize, fan: Option<&str>, fan_before: Option<f64>) {
        let mut g = lock(&self.inner);
        let h = &mut g.peripherals.heaters[i];
        h.clear_target();
        // Targets still queued are from before the end of the run: no-ops
        // when they come due, as after an all-off.
        h.queued = crate::heater::QueuedTargets::default();
        h.record_fan = None;
        h.record = None;
        if let Some(f) = fan
            && let Some(x) = g.peripherals.fans.iter_mut().find(|x| x.cfg.name == f)
        {
            x.duty = fan_before.unwrap_or(0.0);
        }
    }

    /// Asked every 250 ms of a calibration: the machine state (a fault or
    /// halt ends it) and the abort flag (ends it without a fault; the
    /// caller turns the heater off). `stop` is the caller's and may take
    /// the caller's locks: it is asked with the machine lock released (lock
    /// order: a caller's lock, then the machine's; never the other way).
    fn calibration_reading(
        &self,
        i: usize,
        stop: &dyn Fn() -> bool,
    ) -> Result<Option<f64>, MachineError> {
        let temp = {
            let g = lock(&self.inner);
            Self::thermal_state(&g, "calibrate a heater")?;
            g.peripherals.heaters[i].temp
        };
        if self.abort.load(Ordering::SeqCst) || stop() {
            return Err(MachineError::Thermal(
                "heater calibration aborted; the heater is off".into(),
            ));
        }
        Ok(temp)
    }

    fn calibrate_pid_run(
        &self,
        i: usize,
        target: f64,
        progress: &mut dyn FnMut(&str),
        stop: &dyn Fn() -> bool,
    ) -> Result<(kiseki_thermal::pid::RelayResult, f64), MachineError> {
        let clk = self.clock.clone();
        let max = lock(&self.inner).peripherals.heaters[i].cfg.max_power;
        let mut relay = kiseki_thermal::pid::RelayTune::new(target, max);
        progress(&format!(
            "heating to {target:.1} °C, then switching around it until the swing is even"
        ));
        let start = clk.now();
        let (mut duty, mut switched) = (None, start);
        loop {
            clk.sleep(Duration::from_millis(250));
            let Some(t) = self.calibration_reading(i, stop)? else {
                continue;
            };
            let before = relay.cycles().len();
            let d = relay.update(clk.elapsed(start).as_secs_f64(), t);
            if let Some((period, swing)) = relay.cycles().get(before) {
                progress(&format!(
                    "cycle {}: {period:.1} s, swing {swing:.1} °C",
                    before + 1
                ));
            }
            if let Some(r) = relay.result() {
                return Ok((
                    r.map_err(MachineError::Thermal)?,
                    clk.elapsed(start).as_secs_f64(),
                ));
            }
            if duty != Some(d) {
                duty = Some(d);
                switched = clk.now();
                lock(&self.inner).peripherals.heaters[i].manual = Some(d);
            }
            if clk.elapsed(switched) > Duration::from_secs(3600) {
                return Err(MachineError::Thermal(format!(
                    "calibration: {target:.0} °C not crossed in an hour {}",
                    if d > 0.0 {
                        "at full power"
                    } else {
                        "with the heater off"
                    }
                )));
            }
        }
    }

    fn calibrate_run(
        &self,
        i: usize,
        target: f64,
        fan: Option<&str>,
        progress: &mut dyn FnMut(&str),
        stop: &dyn Fn() -> bool,
    ) -> Result<(kiseki_thermal::model::Fit, usize, f64), MachineError> {
        let clk = self.clock.clone();
        progress("measuring the starting temperature (5 s)");
        // Ambient: a steady reading over 5 s.
        let mut samples = Vec::new();
        let t0 = clk.now();
        while clk.elapsed(t0) < Duration::from_secs(5) {
            clk.sleep(Duration::from_millis(250));
            if let Some(t) = self.calibration_reading(i, stop)? {
                samples.push(t);
            }
        }
        let (lo, hi) = samples
            .iter()
            .fold((f64::MAX, f64::MIN), |(a, b), &t| (a.min(t), b.max(t)));
        if samples.len() < 10 || hi - lo > 1.0 {
            return Err(MachineError::Thermal(
                "calibration needs a steady reading to start from (let the heater cool down)"
                    .into(),
            ));
        }
        let half = samples.len() / 2;
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
        let amb = mean(&samples);
        // A block still 15 °C or so too warm passes for steady otherwise.
        if mean(&samples[..half]) - mean(&samples[half..]) > 0.2 {
            return Err(MachineError::Thermal(format!(
                "calibration needs a cold heater: it reads {amb:.1} °C and is still cooling"
            )));
        }
        let mut tune = {
            let mut g = lock(&self.inner);
            let fi = fan.and_then(|f| g.peripherals.fans.iter().position(|x| x.cfg.name == f));
            if let Some(x) = fi.and_then(|k| g.peripherals.fans.get_mut(k)) {
                x.duty = 0.0;
            }
            let h = &mut g.peripherals.heaters[i];
            h.record = Some(Vec::new());
            h.record_fan = fi;
            h.manual = Some(h.cfg.max_power);
            kiseki_thermal::tune::ModelTune::new(
                target,
                amb,
                h.cfg.max_power,
                fan.is_some(),
                h.cfg.ptc,
                crate::heater::monitor_params(&h.cfg),
            )
        };
        let start = clk.now();
        loop {
            if let Some(n) = tune.take_note() {
                progress(&n);
            }
            clk.sleep(Duration::from_millis(250));
            self.calibration_reading(i, stop)?;
            // The samples since the last look, one per report.
            let new = lock(&self.inner).peripherals.heaters[i]
                .record
                .as_mut()
                .map(std::mem::take)
                .unwrap_or_default();
            let mut drive = None;
            for s in new {
                drive = Some(tune.update(s).map_err(|e| {
                    MachineError::Thermal(format!("calibration: {e}; the heater is off"))
                })?);
            }
            if let Some(d) = drive {
                let mut g = lock(&self.inner);
                g.peripherals.heaters[i].manual = Some(d.duty);
                let f = g.peripherals.heaters[i].record_fan;
                if let Some(x) = f.and_then(|k| g.peripherals.fans.get_mut(k)) {
                    x.duty = d.fan;
                }
            }
            if let Some(r) = tune.result() {
                let t = r.map_err(|e| {
                    MachineError::Thermal(format!("calibration: {e}; nothing is saved"))
                })?;
                for n in &t.notes {
                    progress(&format!("note: {n}"));
                }
                return Ok((
                    t.fit,
                    tune.samples().len(),
                    clk.elapsed(start).as_secs_f64(),
                ));
            }
        }
    }
}

/// A socket module's setup error, with what to check when it does not
/// answer as a TMC2209 should.
fn socket_hint(socket: &str, address: u8, e: HostError) -> HostError {
    use kiseki_proto::DriverError as D;
    let why = match &e {
        HostError::Driver(D::NoReply) => format!(
            "the module in socket {socket} does not answer at address {address}: check that it is a TMC2209 in UART mode (the socket's mode jumpers put its PDN_UART on the CS line), that the motor supply is on (the TMC2209's logic runs from VM) and its MS1/MS2 give address {address}"
        ),
        HostError::Driver(D::BadEcho) => format!(
            "socket {socket}'s line does not follow what the MCU sends: another module kind (SPI, a plain stepstick) or jumpers in SPI mode drive it"
        ),
        HostError::Driver(D::BadCrc | D::BadReply | D::Bus) => format!(
            "garbled replies from the module in socket {socket}: wiring or noise on the line"
        ),
        HostError::Driver(D::Busy) => format!(
            "socket {socket}'s line was refused as busy: another driver transaction is running on its device; retry"
        ),
        HostError::DriverCheck(m) if m.contains("VERSION") => {
            format!("the module in socket {socket} is not a TMC2209 ({m})")
        }
        _ => return e,
    };
    HostError::DriverCheck(format!("{why} ({e})"))
}

/// The same for a soldered TMC2209 on its own line, where there is no
/// module or jumper to check.
fn line_hint(stepper: &str, address: u8, e: HostError) -> HostError {
    use kiseki_proto::DriverError as D;
    if !matches!(
        e,
        HostError::Driver(D::NoReply | D::BadCrc | D::BadReply | D::Bus)
    ) {
        return e;
    }
    HostError::DriverCheck(format!(
        "the soldered TMC2209 on stepper {stepper}'s line does not answer properly at address {address}: check that the motor supply is on (the TMC2209's logic runs from VM) and that the board file's address (MS1/MS2 wiring) is right ({e})"
    ))
}

/// The cause in words if `f` is a lock-out fault (latched until reset).
pub fn lock_out_cause(f: &kiseki_proto::Fault) -> Option<String> {
    let s = |t: &str| Some(t.to_string());
    match f.code {
        FaultCode::TickOverrun => s("the motion interrupt overran its budget"),
        FaultCode::InterruptPriority => s("interrupt priorities differ from the firmware's scheme"),
        FaultCode::BootCheck
            if f.detail >> 24 == u32::from(kiseki_proto::boot_check::STEP_OUTPUT) =>
        {
            Some(format!(
                "{}: check {}, GPIO {}",
                kiseki_proto::boot_check::describe(f.detail),
                f.detail & 0xFF,
                f.detail >> 8 & 0xFF
            ))
        }
        FaultCode::BootCheck => s(kiseki_proto::boot_check::describe(f.detail)),
        FaultCode::InternalError if f.detail >> 16 == kiseki_proto::INTERNAL_TICK_REFUSED >> 16 => {
            s("a firmware internal error: a motion tick was refused its state (steps may be lost)")
        }
        FaultCode::InternalError if f.detail >> 16 == kiseki_proto::INTERNAL_STEPS_LOST >> 16 => {
            s("a firmware internal error: the timed step output lost steps")
        }
        FaultCode::InternalError
            if f.detail >> 16 == kiseki_proto::INTERNAL_WATCHDOG_SCOPE >> 16 =>
        {
            Some(format!(
                "a firmware internal error at boot: a watchdog reset would not reset the pins (PSM WDSEL {:#07x} without RESETS, bit 3), so a hang could leave them driven",
                f.detail & 0xFFFF
            ))
        }
        FaultCode::InternalError => s("a firmware internal error"),
        FaultCode::StepGateClosed => Some(format!(
            "the motion tick stopped with motion in flight: the step playback's dead-man gate closed ({} placed steps not played, dropped)",
            f.detail
        )),
        FaultCode::StepStreamStopped => Some(format!(
            "the step playback stream of GPIO port {} stopped or fell out of step ({} steps not played, dropped)",
            char::from(b'A'.wrapping_add((f.detail >> 24) as u8)),
            f.detail & 0xFF_FFFF
        )),
        FaultCode::StepRingOverflow => Some(format!(
            "the step output could not place {} steps in its playback rings",
            f.detail
        )),
        _ => None,
    }
}

#[cfg(test)]
mod lock_out_cause_tests {
    use super::*;
    use kiseki_proto::{Fault, FaultSource, Severity};

    fn f(code: FaultCode, detail: u32) -> Fault {
        Fault {
            source: FaultSource::System,
            code,
            severity: Severity::Shutdown,
            tick: 0,
            detail,
        }
    }

    /// The step playback's lock-outs are named with their port and counts.
    #[test]
    fn step_playback_lock_outs_are_named() {
        let g = lock_out_cause(&f(FaultCode::StepGateClosed, 3)).unwrap();
        assert!(
            g.contains("dead-man gate closed") && g.contains("3 placed steps"),
            "{g}"
        );
        let d = kiseki_proto::step_stream_detail(3, 17);
        let s = lock_out_cause(&f(FaultCode::StepStreamStopped, d)).unwrap();
        assert!(s.contains("GPIO port D") && s.contains("17 steps"), "{s}");
        // The count saturates at 24 bits, the port stays.
        let d = kiseki_proto::step_stream_detail(4, u32::MAX);
        assert_eq!(d, 4 << 24 | 0xFF_FFFF);
        let o = lock_out_cause(&f(FaultCode::StepRingOverflow, 5)).unwrap();
        assert!(o.contains("could not place 5 steps"), "{o}");
        assert_eq!(lock_out_cause(&f(FaultCode::Late, 0)), None);
        // The PIO step output's boot check names its check and GPIO.
        let d =
            kiseki_proto::boot_check::detail(kiseki_proto::boot_check::STEP_OUTPUT, 5 | 11 << 8);
        let b = lock_out_cause(&f(FaultCode::BootCheck, d)).unwrap();
        assert!(
            b.contains("never arms") && b.ends_with("check 5, GPIO 11"),
            "{b}"
        );
    }

    /// Each `InternalError` cause in words; an unknown one stays generic.
    #[test]
    fn internal_error_causes_are_named() {
        let w = lock_out_cause(&f(
            FaultCode::InternalError,
            kiseki_proto::INTERNAL_WATCHDOG_SCOPE | 0x1_fff4 & 0xFFFF,
        ))
        .unwrap();
        assert!(
            w.contains("watchdog reset would not reset the pins") && w.contains("WDSEL 0x0fff4"),
            "{w}"
        );
        let r = lock_out_cause(&f(
            FaultCode::InternalError,
            kiseki_proto::INTERNAL_TICK_REFUSED | 2,
        ))
        .unwrap();
        assert!(r.contains("refused its state"), "{r}");
        let l = lock_out_cause(&f(
            FaultCode::InternalError,
            kiseki_proto::INTERNAL_STEPS_LOST | 9,
        ))
        .unwrap();
        assert!(l.contains("lost steps"), "{l}");
        assert_eq!(
            lock_out_cause(&f(FaultCode::InternalError, 77 << 16)).as_deref(),
            Some("a firmware internal error")
        );
    }
}

#[cfg(test)]
mod kinematics_error_tests {
    use super::*;

    #[test]
    fn an_unreachable_target_is_a_refusal_naming_it() {
        let e = unreachable_refusal([1.5, -2.0, 30.0], &Unreachable("outside the arms".into()));
        assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
        assert_eq!(
            e.to_string(),
            "X1.5 Y-2 Z30: the kinematics cannot reach it: outside the arms"
        );
    }

    #[test]
    fn a_line_leaving_the_workspace_is_a_refusal_naming_it() {
        let e = unreachable_line_refusal(
            [0.0, 0.0, 5.0],
            [120.0, 0.5, 5.0],
            &Unreachable("passes the centre".into()),
        );
        assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
        assert_eq!(
            e.to_string(),
            "move X0 Y0 Z5 -> X120 Y0.5 Z5: the kinematics cannot reach it: passes the centre"
        );
    }

    #[test]
    fn a_linear_kinematics_has_its_exact_map_and_every_line() {
        use kiseki_config::KinematicsKind;
        let rows = vec![
            [1.0, 1.0, 0.0],
            [1.0, -1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 0.0],
        ];
        let k =
            Kinematics::new(KinematicsKind::CoreXy, rows.clone()).unwrap_or_else(|e| panic!("{e}"));
        let m = exact_map(&k).unwrap_or_else(|e| panic!("{e}"));
        for (i, r) in rows.iter().enumerate() {
            assert_eq!(m.row(i).map(f64::to_bits), r.map(f64::to_bits));
        }
        assert_eq!(k.check_move([-1e6, 3.0, 0.0], [1e6, -4.0, 9.0]), Ok(()));
        assert!(k.motors_from_toolhead([1e6, -1e6, 1e6], None).is_ok());
    }

    #[test]
    fn the_fitted_segments_refusal_says_why() {
        let e = MachineError::Refused(crate::kinematics::NEEDS_FITTED_SEGMENTS.into());
        assert!(e.to_string().contains("fitted segments"), "{e}");
    }

    #[test]
    fn no_position_tells_to_home() {
        assert!(MachineError::NoPosition.to_string().contains("home first"));
    }
}

#[cfg(test)]
mod range_tests {
    use super::*;

    #[test]
    fn usable_readings_are_finite_and_fresh() {
        let ms = Duration::from_millis;
        assert_eq!(usable_reading(Some(20.0), Some(ms(0))), Some(20.0));
        assert_eq!(usable_reading(Some(20.0), Some(ms(1000))), Some(20.0));
        assert_eq!(usable_reading(Some(20.0), Some(ms(1001))), None, "stale");
        assert_eq!(usable_reading(Some(20.0), None), None, "never reported");
        assert_eq!(usable_reading(None, Some(ms(0))), None, "no reading");
        assert_eq!(usable_reading(Some(f64::NAN), Some(ms(0))), None);
        assert_eq!(usable_reading(Some(f64::INFINITY), Some(ms(0))), None);
    }

    #[test]
    fn the_range_is_closed() {
        assert!(in_range(20.0, 20.0, Some(20.0)));
        assert!(in_range(-5.0, -10.0, Some(-5.0)));
        assert!(!in_range(19.999, 20.0, Some(30.0)));
        assert!(!in_range(30.001, 20.0, Some(30.0)));
        assert!(in_range(1e6, 0.0, None));
    }
}

#[cfg(all(test, feature = "sim"))]
#[allow(clippy::unwrap_used)]
mod axis_jump_tests {
    use super::*;
    use crate::lookahead::junction_speed;

    /// The Ender 3 fixture (toolhead 2000 mm/s², Z 100), with `y_accel` as
    /// Y's own limit.
    fn config(y_accel: Option<f64>) -> PrinterConfig {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut cfg = PrinterConfig::load(
            root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &kiseki_config::LoadOptions::default(),
        )
        .unwrap();
        if let Some(a) = y_accel {
            cfg.axes[Axis::Y.index()].max_accel = a;
        }
        crate::sim::with_model_calibration(cfg)
    }

    /// The cornering a machine with this config plans with.
    fn cornering(cfg: &PrinterConfig) -> Cornering {
        let so = crate::sim::SimOptions {
            clock: Some(kiseki_time::World::new(5)),
            ..Default::default()
        };
        let (_sim, links) = crate::sim::SimPrinter::spawn(cfg, &so).unwrap();
        let m = Machine::start(cfg.clone(), links, Default::default()).unwrap();
        m.cornering
    }

    #[test]
    fn an_axis_has_a_jump_limit_only_below_the_toolheads_acceleration() {
        let cfg = config(None);
        let k = cfg.kinematics;
        // sqrt(8 δ a_i) with δ = v_sc² (√2 - 1) / a.
        let jump = |a: f64| {
            let shallow = (8.0 * (2f64.sqrt() - 1.0)).sqrt();
            shallow * k.square_corner_velocity * (a / k.max_accel).sqrt()
        };
        let z = jump(cfg.axis(Axis::Z).max_accel);
        let inf = f64::INFINITY;
        let check = |cfg: &PrinterConfig, want: [f64; 3]| {
            let got = cornering(cfg).axis_jump;
            for (g, w) in got.iter().zip(want) {
                assert!(*g == w || (g - w).abs() < 1e-9, "{got:?}, not {want:?}");
            }
        };
        check(&cfg, [inf, inf, z]);
        // At the toolhead's or above: no effect, for Z too.
        let mut above = config(Some(k.max_accel * 2.0));
        above.axes[Axis::Z.index()].max_accel = k.max_accel;
        check(&above, [inf; 3]);
        let quarter = config(Some(k.max_accel / 4.0));
        check(&quarter, [inf, jump(k.max_accel / 4.0), z]);
    }

    /// The limit an axis would have at the toolhead's own acceleration
    /// never slows a corner, at any angle: an axis just below it corners
    /// as one at it.
    #[test]
    fn the_jump_limit_starts_where_the_vector_limit_ends() {
        let cfg = config(None);
        let k = cfg.kinematics;
        let free = Cornering::from_square_corner(k.square_corner_velocity, k.max_accel, 1.0);
        let mut c = free;
        c.axis_jump = [(8.0 * k.max_accel * free.deviation).sqrt(); 3];
        let line = |a: [f64; 2], b: [f64; 2]| {
            let at = |p: [f64; 2]| [p[0], p[1], 0.0, 0.0];
            MoveSpec::line(at(a), at(b), 1e4, k.max_accel).unwrap()
        };
        let mut least = f64::INFINITY;
        for i in 1..1800 {
            let t = (f64::from(i) * 0.1).to_radians();
            let a = line([0.0, 0.0], [10.0, 0.0]);
            let b = line([10.0, 0.0], [10.0 + 10.0 * t.cos(), 10.0 * t.sin()]);
            let v = junction_speed(&a, &b, &free);
            assert!((junction_speed(&a, &b, &c) - v).abs() < 1e-9 * v, "{i}");
            let step = v * (b.dir[1] - a.dir[1]).abs();
            least = least.min(c.axis_jump[1] / step);
        }
        // And it is no looser than that: a shallow corner reaches it.
        assert!((1.0..1.001).contains(&least), "{least}");
    }

    /// Limits changed at run time never raise an axis' jump above the
    /// config's, and give none to an axis without one.
    #[test]
    fn run_time_limits_only_lower_the_jump() {
        let cfg = config(Some(500.0));
        let base = cornering(&cfg);
        let mut slow = ToolheadLimits::of_config(&cfg);
        slow.accel = 200.0;
        assert_eq!(slow.cornering(&cfg, base).axis_jump, base.axis_jump);
        let mut gentle = ToolheadLimits::of_config(&cfg);
        gentle.square_corner_velocity /= 2.0;
        assert_eq!(
            gentle.cornering(&cfg, base).axis_jump,
            base.axis_jump.map(|j| j / 2.0)
        );
    }
}
