// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Integration tests of the G-code layer (the `sim` feature).
//!
//! One test binary for the crate's integration tests: each module was a
//! test binary of its own, merged so the crate's tests compile and link
//! once. A test is named
//! `<module>::<test>`, e.g. `cargo test-quick -E 'test(/^safety::/)'`.
//! Run these through nextest only (one process per test); plain
//! `cargo test` would run them as threads of one process, and some
//! modules hold process-global state (docs/development.md "Checks").
#![allow(missing_docs)]

mod arcs;
mod ender3_skr_mini_eddy;
mod exclude_object;
mod factors;
mod gcode;
mod gcode_offset;
mod idle_timeout;
mod job;
mod job_console;
mod job_drain;
mod job_room;
mod job_shaper_restore;
mod job_shaping;
mod job_still;
mod kin_nonlinear;
mod load_cell;
mod macros;
mod mesh;
mod neopixel;
mod periph;
mod precise_dma;
mod precise_ring;
mod precise_ring_f1;
mod precise_ring_f4;
mod precise_ring_h7;
mod print;
mod resonance_towers;
mod retraction;
mod safety;
mod skr_pico;
mod standing_segments;
mod stepgen_compare;
mod timed;
mod tmc_field;
mod toolhead;
mod velocity_limit;

/// Whether a stepper of `role` moves `axis` (test fixture: the linear
/// kinds' row pattern, written out here; the machine asks the kinematics).
pub fn role_moves(d: kiseki_config::Drives, axis: kiseki_config::Axis) -> bool {
    use kiseki_config::{Axis, Role};
    matches!(
        (d.role(), axis),
        (Some(Role::X | Role::A | Role::B), Axis::X)
            | (Some(Role::Y | Role::A | Role::B), Axis::Y)
            | (Some(Role::Z), Axis::Z)
    )
}
