// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Integration tests of the G-code layer (the `sim` feature).
//!
//! One test binary for the crate's integration tests: each module was a
//! test binary of its own, merged so the crate's tests compile and link
//! once (docs/iteration-speed-proposal.md). A test is named
//! `<module>::<test>`, e.g. `cargo test-quick -E 'test(/^safety::/)'`.
//! Run these through nextest only (one process per test); plain
//! `cargo test` would run them as threads of one process, and some
//! modules hold process-global state (docs/development.md "Checks").
#![allow(missing_docs)]

mod arcs;
mod ender3_skr_mini_eddy;
mod exclude_object;
mod gcode;
mod gcode_offset;
mod job;
mod job_console;
mod job_shaper_restore;
mod job_shaping;
mod macros;
mod mesh;
mod neopixel;
mod periph;
mod print;
mod resonance_towers;
mod retraction;
mod safety;
mod timed;
mod velocity_limit;
