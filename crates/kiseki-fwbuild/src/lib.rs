// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `cargo build-fw`: builds the firmware image of one board.
//!
//! A thin driver (`docs/firmware-build-proposal.md`): [`args`] parses the
//! command line, [`plan`] resolves it, with the board file and the chip table
//! of `kiseki-board`, into a [`plan::Plan`] (the resolved-options file text,
//! the cargo command line, the environment rules, the output paths; a pure
//! function, tested without running cargo), and [`run`] writes the options file
//! and runs cargo inside `fw/`. This is generic-board mode (slice 2);
//! printer-config mode is slice 3.

pub mod args;
pub mod plan;
pub mod run;
