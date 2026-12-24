// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Integration tests of the daemon. The tests that nextest filters name by
//! binary stay binaries of their own: `ownership`, `real_device` and the
//! `realtime` test group's `server`, `signal`, `devices`, `oneshot_bin`.
//!
//! One test binary for the crate's integration tests: each module was a
//! test binary of its own, merged so the crate's tests compile and link
//! once. A test is named
//! `<module>::<test>`, e.g. `cargo test-quick -E 'test(/^daemon::/)'`.
//! Run these through nextest only (one process per test); plain
//! `cargo test` would run them as threads of one process, and some
//! modules hold process-global state (docs/development.md "Checks").
#![allow(missing_docs)]

mod actions;
mod batch;
mod can_bridge;
mod capabilities;
mod control;
mod control_page;
mod daemon;
mod diagnostics;
mod driver_reg;
mod eddy;
mod exclude_object;
mod ext;
mod failed_bringup;
mod fatal;
mod files;
mod firmware;
mod gaps;
mod host_process;
mod idle_liveness;
mod idle_timeout;
mod kin_nonlinear;
mod lag_plugin;
mod macro_objects;
mod macros;
mod monitor_feed;
mod objects;
mod octoprint;
mod on_bed;
mod oneshot;
mod outside_wake;
mod panic_hook;
mod replay;
mod resonance;
mod setup;
mod setup_board;
mod setup_firmware;
mod setup_flash;
mod setup_schema;
mod shutdown_host_lost;
mod stages;
mod standin;
mod still_commands;
mod streams;
mod token;
mod toolhead_ids;
mod upload;
