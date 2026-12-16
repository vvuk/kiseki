// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-fw` (`cargo fw` in a checkout): builds the firmware image of one device
//! of a printer config, or of a board with no config.
//!
//! A thin driver: [`args`] parses the
//! command line, [`plan`] resolves it, with the board file and the chip table
//! of `kiseki-board`, into a [`plan::Plan`] (the resolved-options file text,
//! the cargo command line, the environment rules, the output paths; a pure
//! function, tested without running cargo), and [`run`] writes the options file
//! and runs cargo inside `fw/`. Printer-config mode ([`printer`]) derives
//! the options from a printer config's device; board mode ([`board`],
//! `--board ID`) builds a config in memory from the board and `--config-node`
//! layers and derives them the same way; test config mode ([`testcfg`]) turns a
//! `fw/test-configs/` file into the equivalent board-mode or printer-config
//! command. [`flash`] hands the image to `kiseki-flash` for `flash` and
//! `debug-run`; [`saved`] keeps a release package's built images, keyed on
//! the firmware [`source`] id. [`remote`] and [`bundle`] carry a build to
//! another machine and its images back (`build-request`, `build` of a
//! request zip, `import`); [`daemon`] is the client of a printer daemon
//! for `build --printer` and of [`listen`], the printer's side of `build
//! --use-remote-builder`, for `remote-builder`.

// Output goes through kiseki-term or `write!` to a stream, never `print!`:
// the macros panic on a closed pipe or a hangup (docs/development.md,
// "CLI messages").
#![warn(clippy::print_stdout, clippy::print_stderr)]

pub mod args;
pub mod board;
pub mod bundle;
pub mod daemon;
pub mod flash;
pub mod listen;
pub mod plan;
pub mod printer;
pub mod remote;
pub mod run;
pub mod saved;
pub mod source;
pub mod testcfg;
