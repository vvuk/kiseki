// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `cargo build-fw`: builds the firmware image of one device of a printer
//! config, or of a board with no config.
//!
//! A thin driver (`docs/firmware-build-proposal.md`): [`args`] parses the
//! command line, [`plan`] resolves it, with the board file and the chip table
//! of `kiseki-board`, into a [`plan::Plan`] (the resolved-options file text,
//! the cargo command line, the environment rules, the output paths; a pure
//! function, tested without running cargo), and [`run`] writes the options file
//! and runs cargo inside `fw/`. Generic-board mode (`--board`) takes the
//! options from flags; printer-config mode ([`printer`]) derives them from a
//! printer config's device. [`flash`] hands the image to `kiseki-flash`
//! for `--flash`.

pub mod args;
pub mod flash;
pub mod plan;
pub mod printer;
pub mod run;
