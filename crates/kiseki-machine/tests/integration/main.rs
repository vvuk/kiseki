// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Integration tests of the machine layer (the `sim` feature). The serial
//! step's `realtime` tests stay a binary of their own.
//!
//! One test binary for the crate's integration tests: each module was a
//! test binary of its own, merged so the crate's tests compile and link
//! once. A test is named
//! `<module>::<test>`, e.g. `cargo test-quick -E 'test(/^thermal::/)'`.
//! Run these through nextest only (one process per test); plain
//! `cargo test` would run them as threads of one process, and some
//! modules hold process-global state (docs/development.md "Checks").
#![allow(missing_docs)]

#[path = "../common/mod.rs"]
mod common;

mod accel;
mod accel_live;
mod accel_record;
mod accel_share;
mod advance_live;
mod bed_scan;
mod bridge;
mod bringup;
mod clock_frame;
mod clock_wrap;
mod continuous;
mod corexy_mapping;
mod determinism;
mod driver_reg;
mod eddy_correction;
mod eddy_guard;
mod eddy_probe;
mod emergency_stop;
mod extruder;
mod failed_bringup;
mod faulted_release;
mod g28_unhome;
mod gantry_level;
mod gantry_level_eddy;
mod halt;
mod history;
mod homing_halted;
mod homing_hop;
mod host_loss;
mod identity;
mod idle_timeout;
mod inputs;
mod kin_golden;
mod kin_limits;
mod kin_nonlinear;
mod late_ticks;
mod liveness;
mod load_cell;
mod load_cell_homing;
mod lookahead;
mod machine;
mod mesh;
mod motion;
mod motor_groups;
mod motor_offset;
mod move_times;
mod octopus;
mod periph;
mod planner;
mod planner_golden;
mod probe;
mod resonance;
mod review;
mod review2;
mod rotor_error;
mod rt_default;
mod segment_resend;
mod sensor_dma;
mod sensor_only;
mod sensorless;
mod session_end;
mod shaping;
mod shaping_limits;
mod single_approach;
mod slow_uplink;
mod stall_tune;
mod step_edges;
mod stepper_move;
mod sv06_ace;
mod tap;
mod tap_points;
mod tap_safety;
mod tap_sensitivity;
mod telemetry;
mod thermal;
mod tmc5160;
mod tmc_field;
mod tx_backpressure;
mod ztilt;
mod ztilt_coarse;
mod ztilt_eddy;
mod ztilt_two;
