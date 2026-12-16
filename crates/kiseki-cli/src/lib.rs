// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The client of a running `ks-printer` as a library: what the `ks`
//! binary (`main.rs`) runs, and what `ks-tui` (`kiseki-tui`) shares with it
//! (the connection and command words `client`, the console runner
//! `console`, the line editor `editor`, the terminal pieces `term`).
//!
//! The library target exists so that both binaries use one console
//! runner (docs/proposals/tui-proposal.md section 3.1); `ks` itself is
//! unchanged by it.
#![forbid(unsafe_code)]
// Output goes through `writeln!` on a stream (kiseki-term): `println!` panics
// on a closed pipe or a hangup.
#![warn(clippy::print_stdout, clippy::print_stderr)]

pub mod cli;
pub mod client;
pub mod console;
pub mod editor;
pub mod monitor_cmd;
pub mod monitor_tui;
#[cfg(test)]
mod monitor_tui_render_test;
pub mod term;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[cfg(test)]
mod tests_client;
pub mod tui;
