// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-tui`: the full-screen terminal front end of one running
//! `ks-printer`: the shell on
//! every screen (top bar with the stop, tabs, banner, footer), the
//! Console tab (what `ks tui` was), the emergency stop on Ctrl-\ pressed
//! twice on its own thread and connection, and a session that survives a
//! lost daemon.
//!
//! Threads: the input thread (`input.rs`) reads the terminal, recognises
//! the stop and sends it (`stop.rs`); the main thread runs the console
//! runner of `kiseki_cli::console` with the [`app::App`] as its front end
//! and reconnects (`session.rs`); the Monitor tab's feed has a thread and
//! a TCP connection of its own (`feed.rs`), started when the tab is first
//! shown.
#![forbid(unsafe_code)]
#![warn(clippy::print_stdout, clippy::print_stderr)]

pub mod app;
pub mod ask;
pub mod bg;
pub mod calib;
pub mod calib_tools;
pub mod console_tab;
pub mod dashboard;
pub mod dump;
pub mod feed;
pub mod field;
pub mod gfx;
pub mod held;
pub mod history;
pub mod input;
pub mod macros;
pub mod monitor;
pub mod mouse;
pub mod numbers;
pub mod oper;
pub mod panel;
pub mod panels;
pub mod panels2;
pub mod rules;
pub mod session;
pub mod settings;
pub mod shell;
pub mod stop;
pub mod theme;
pub mod tty;
pub mod upload;

#[cfg(test)]
mod tests_cal;
#[cfg(test)]
mod tests_caps;
#[cfg(test)]
mod tests_dash;
#[cfg(test)]
mod tests_e2e;
#[cfg(test)]
mod tests_feed;
#[cfg(test)]
mod tests_gate;
#[cfg(test)]
mod tests_s2fix;
#[cfg(test)]
mod tests_s3;
#[cfg(test)]
mod tests_s5;
#[cfg(test)]
mod tests_s5final;
#[cfg(test)]
mod tests_s5fix;
#[cfg(test)]
mod tests_s6;
#[cfg(test)]
mod tests_s6fix;
#[cfg(test)]
mod tests_screens;
