// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Machine errors.

use crate::State;
use kiseki_host::HostError;

/// Everything that can go wrong above the device protocol.
#[derive(Debug, thiserror::Error)]
pub enum MachineError {
    /// The printer config does not load.
    #[error("{0}")]
    Config(#[from] kiseki_config::Error),
    /// A device's link could not be opened.
    #[error("device `{device}`: cannot open {link}: {msg}")]
    Open {
        /// Device name.
        device: String,
        /// What was opened.
        link: String,
        /// Why not.
        msg: String,
    },
    /// A device did not answer identify.
    #[error(
        "device `{device}` does not answer on {link} ({source}); is it powered, flashed and connected?"
    )]
    NoAnswer {
        /// Device name.
        device: String,
        /// Link description.
        link: String,
        /// Underlying error.
        source: HostError,
    },
    /// [`crate::Machine::recover`] was refused by its owner's gate
    /// ([`crate::Machine::set_recover_gate`]): the machine stays faulted.
    #[error(
        "recover refused: an emergency stop is latched; it needs a recover requested after the stop"
    )]
    RecoverRefused,
    /// A device request failed.
    #[error("device `{device}`: {source}")]
    Device {
        /// Device name.
        device: String,
        /// Underlying error.
        source: HostError,
    },
    /// The device on a link reports another device id than the config.
    #[error(
        "device `{device}`: the device on {link} reports id `{got}`, the config says `{expected}`; fix `id=` or connect the right device"
    )]
    IdMismatch {
        /// Device name.
        device: String,
        /// Link description.
        link: String,
        /// Configured id.
        expected: String,
        /// Reported id.
        got: String,
    },
    /// The device on a link reports the config's `previous-id=`: the board was
    /// renamed in the config but still runs an image with its old id. The host
    /// never connects to it (user decision 2026-12-01); the text is
    /// [`crate::devices::previous_id_warning`].
    #[error(
        "device `{device}`: the device on {link} reports id `{got}`, the config says `{expected}`; {}",
        crate::devices::previous_id_warning(.device, .expected, .got)
    )]
    PreviousId {
        /// Device name.
        device: String,
        /// Link description.
        link: String,
        /// Configured id.
        expected: String,
        /// Reported id (the configured `previous-id`).
        got: String,
    },
    /// The firmware was built from another board definition.
    #[error(
        "device `{device}` runs firmware built for another board definition: device board hash {got:#018x}, \
         `{board}` from {file} with its link hashes to {expected:#018x}; check the link choice (the config's `link`, the firmware's `KISEKI_LINK`), rebuild the firmware from that board file for that link and flash it"
    )]
    BoardMismatch {
        /// Device name.
        device: String,
        /// Board id in the config.
        board: String,
        /// Board file.
        file: String,
        /// Hash of the loaded board file.
        expected: u64,
        /// Hash the device reports.
        got: u64,
    },
    /// The firmware was built for another link.
    #[error(
        "device `{device}` firmware was built for a {got:?} link, the config uses link `{link}` ({expected:?}); rebuild the firmware for that link and flash it"
    )]
    LinkMismatch {
        /// Device name.
        device: String,
        /// Config link name.
        link: String,
        /// Expected kind.
        expected: kiseki_proto::LinkKind,
        /// Reported kind.
        got: kiseki_proto::LinkKind,
    },
    /// The device is locked out until reset (`TickOverrun`,
    /// `InterruptPriority`, `BootCheck`, `InternalError`): it answers, but refuses motion,
    /// enables and heating.
    #[error(
        "device `{device}` is locked out until reset: {fault:?} (detail {:#010x}): {why}; it still answers identify and `kiseki/bootloader/enter`",
        fault.detail
    )]
    LockedOut {
        /// Device name.
        device: String,
        /// The latched fault.
        fault: kiseki_proto::Fault,
        /// The cause in words.
        why: &'static str,
    },
    /// A resource the config uses is not on the device.
    #[error("device `{device}`: {what}")]
    MissingResource {
        /// Device name.
        device: String,
        /// What is missing.
        what: String,
    },
    /// The device's driver differs from the config.
    #[error("stepper `{stepper}`: {msg}")]
    DriverMismatch {
        /// Stepper.
        stepper: String,
        /// What differs.
        msg: String,
    },
    /// Driver setup failed.
    #[error("stepper `{stepper}`: driver setup failed: {source}")]
    DriverSetup {
        /// Stepper.
        stepper: String,
        /// Underlying error.
        source: HostError,
    },
    /// Operation not allowed in this state.
    #[error("cannot {op} while the machine is {state}")]
    State {
        /// Operation.
        op: &'static str,
        /// Current state.
        state: State,
    },
    /// Axes must be homed first.
    #[error("axis {axes} not homed; home first (`home` or G28)")]
    NotHomed {
        /// Axis letters.
        axes: String,
    },
    /// A target outside the axis limits.
    #[error("{axis} {value} is outside the axis limits {min}..{max}")]
    OutOfLimits {
        /// Axis.
        axis: kiseki_config::Axis,
        /// Requested.
        value: f64,
        /// Lower limit.
        min: f64,
        /// Upper limit.
        max: f64,
    },
    /// The machine faulted (all devices halted).
    #[error(
        "machine faulted: {0}; all devices halted, run `recover` (M999) after fixing the cause"
    )]
    Faulted(String),
    /// Homing failed.
    #[error("homing {axis}: {msg}")]
    Homing {
        /// Axis.
        axis: kiseki_config::Axis,
        /// What happened.
        msg: String,
    },
    /// Z tilt levelling or probing at a point failed (the message says
    /// which corrections stay applied and whether Z is still homed).
    #[error("z-tilt: {0}")]
    ZTilt(String),
    /// Bed mesh measurement or application failed (no mesh was applied).
    #[error("bed-mesh: {0}")]
    Mesh(String),
    /// A probe operation (calibration, reading) failed.
    #[error("eddy probe: {0}")]
    EddyProbe(String),
    /// Refused before anything was sent; the machine is unchanged.
    #[error("refused (nothing was sent, machine unchanged): {0}")]
    Refused(String),
    /// A heater wait or calibration did not complete (the machine is not
    /// faulted by it; the heater keeps its target unless stated).
    #[error("{0}")]
    Thermal(String),
    /// An axis's configured speed needs more steps per motion tick than a
    /// device can emit.
    #[error(
        "stepper `{stepper}` on device `{device}`: axis {axis} at its max-velocity needs {need:.0} microsteps/s, the device emits at most {limit:.0}; lower the axis max-velocity to {max_velocity:.1} mm/s or below, or use fewer microsteps"
    )]
    StepRate {
        /// Stepper.
        stepper: String,
        /// Device name.
        device: String,
        /// Axis.
        axis: kiseki_config::Axis,
        /// Microsteps per second needed.
        need: f64,
        /// Device limit, microsteps per second.
        limit: f64,
        /// Largest reachable axis velocity, mm/s.
        max_velocity: f64,
    },
}
