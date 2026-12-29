// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Kiseki host machine layer: from a printer config to a homed machine that
//! moves in toolhead space (`docs/host-architecture.md`, "Machine").
//!
//! * [`Machine`]: bring-up (connect every device behind a relay hub,
//!   identify, check board hash, link, motors, inputs and drivers against
//!   the config, clock sync), driver setup, enable/disable, supervision
//!   (background clock service, fault policy), moves, homing, shutdown.
//! * [`kinematics`]: cartesian and CoreXY (linear) kinematics.
//! * [`planner`]: one rest-to-rest move: trapezoid within the limits, mapped
//!   exactly to order-2 wire segments per motor.
//! * `homing`: per-axis homing on triggered moves.
//! * [`sim`] (feature `sim`): a simulated printer built from a config.
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

/// A diagnostic line on stderr that never panics: `eprintln!` panics when
/// stderr is closed, and these lines are written on the fault and
/// shutdown paths (a panic there would skip the release).
macro_rules! note {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($t)*);
    }};
}

pub mod accel_live;
pub mod accel_record;
pub mod bridge;
pub mod contain;
pub mod devices;
mod driver_reg;
pub mod emergency_stop;
mod error;
mod gantry_level;
mod guard;
mod health;
mod history;
mod homing;
mod idle;
pub mod kinematics;
pub mod lookahead;
mod machine;
mod measure;
mod motor_groups;
mod motor_offset;
mod move_log;
mod references;
mod resend;
pub use accel_record::{AccelRecordRequest, AccelRecording};
pub use kiseki_thermal::pid::PidGains;
pub use measure::{
    ALIGN_LIMIT_MS, ALIGN_MAX_MS, AlignBound, ClockWorst, MeasureCheck, MeasureProgress,
    MeasureRequest, MeasureResult, SweepRecording, SweepSample, SweepTiming,
};
pub use motor_groups::{JOIN_BUSY_TRIES, JOIN_BUSY_WAIT};
pub use move_log::{Cruise, MotorCruise, MoveTimes};
pub mod mesh;
pub mod neopixel;
pub use kiseki_config::mesh::MeshMethod;
pub use mesh::{BedMesh, MeshArea, MeshEvent, MeshReadout, MeshRegion, MeshStats, mesh_region};
mod eddy_correction;
pub mod eddy_probe;
pub mod load_cell;
mod load_cell_probe;
pub use load_cell::LoadCellReadReport;
pub use load_cell_probe::{
    CALIBRATE_DELAY_MAX_ERROR_PERIODS, CALIBRATE_DELAY_MAX_SAMPLES, CALIBRATE_DELAY_MIN_SAMPLES,
    CALIBRATE_DELAY_SAMPLES, DelayCalibration, FIT_WINDOW_MM,
};
pub mod excite;
pub mod heater;
pub mod offset;
pub mod peripherals;
pub mod planner;
pub mod probe;
pub use heater::{HeaterRun, HeaterStatus, HoldStats};
pub use neopixel::{NeopixelStatus, PixelRange};
pub use offset::{
    Band, MotorOffset, OffsetBounds, OffsetCaller, OffsetChange, OffsetControl, OffsetEvent,
    OffsetGone, OffsetStatus, OffsetsGone, TraceSample,
};
pub use peripherals::{FanStatus, LedStatus, SensorStatus};
pub use probe::{PointProbe, ProbeKind, ProbeMethod, ProbeRequest};
mod queue;
pub mod resonance;
mod scan;
mod seg_budget;
pub mod shaping;
pub use shaping::Shaping;
#[cfg(feature = "sim")]
pub mod sim;
mod stall;
mod tap;
mod tap_save;
mod tap_sensitivity;
mod tmc_field;
pub use tmc_field::{TmcField, TmcFieldSet};
pub mod telemetry;
mod toolhead;
pub use toolhead::ExtruderState;
pub mod trajectory;
pub mod ztilt;
pub use gantry_level::{CorrectionLimit, GantryLevelEvent, GantryLevelParams, GantryLevelReport};
pub use ztilt::{ZTiltEvent, ZTiltReport};

pub use driver_reg::DriverRegister;
pub use eddy_correction::EddyCorrection;
pub use eddy_probe::{
    EddyProbeCalibrationReport, EddyProbeMeasurement, EddyProbeSessionInfo, EddyProbeStatus,
    SweepEvent,
};
pub use emergency_stop::{StopBy, StopNotice};
pub use error::MachineError;
pub use guard::{
    GUARD_HEIGHT_MAX, GUARD_LIFT_MARGIN, GuardReading, GuardStop, GuardedTravel, KEEP_HOMED_SPEED,
    guard_height,
};
pub use history::{NoPosition, PastMotor, PastPosition};
pub use homing::{Approach, HomingReport};
pub use idle::BusyHold;
pub use kiseki_link::owner::{Ownership, held_here};
pub use machine::{
    AbortHold, ActionCheck, ActionSet, AdvanceLimits, BAUD_NOTE_PPM, BAUD_REFUSE_PPM, Calibration,
    ClearedFault, DeviceEnd, DeviceStatus, DrainTicket, EndstopStatus, FORCE_MOVE_SPEED,
    HaltPendingHold, Machine, MachineLink, MachineOptions, MotorGroupStatus, MotorPosition,
    MoveReport, OpenOptions, PidCalibration, Position, RANGE_WAIT_MAX, RANGE_WAIT_POLL, RangeWait,
    RecoverGate, STEPPER_MOVE_MAX, STEPPER_MOVE_SPEED, ShapedLimits, Shapers, State, Status,
    TempWait, TemperatureSource, ToolheadLimits, can_ids, check_port_baud, claim_devices,
    device_claims, lock_out_cause, open_links, open_links_report, open_links_with, pid_config_text,
};
pub(crate) use machine::{BUZZ_CYCLES, BUZZ_MM, BUZZ_PAUSE};
pub use queue::{
    ActionContext, AllowExtrusion, CapturedMove, ExtrusionGuard, MAX_PLANNED_AHEAD, MotionStats,
    PENDING_AHEAD, PeriodicTask, PrintAction, QueueHealth, QueueOptions,
};
pub use references::{MotorChange, MotorEvent, MotorMark};
pub use stall::StallTuneReport;
pub use tap::{Tap, TapPoint};
pub use tap_save::SavedOffset;
pub use tap_sensitivity::{SensitivityEvent, TapSensitivity};
