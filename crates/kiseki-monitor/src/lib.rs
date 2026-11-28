// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-monitor`: a live view of a Kiseki host's telemetry tap
//! (`docs/monitor.md`). A separate process: the host only writes counters
//! to a socket; everything here (history, charts, the web feed) costs the
//! host nothing.
//!
//! * [`source`]: the live tap (reconnecting), or a recording replayed
//!   through the same path; `--record` writes what arrives.
//! * [`history`]: bounded history (full rate, then decimated).
//! * [`tui`]: the terminal UI (ratatui).
//! * [`web`]: WebSocket feed and static files for the web UI.
#![forbid(unsafe_code)]
// A real-time tool outside the host: it never runs in a virtual world,
// so it reads the system clock, sleeps and spawns threads directly.
#![allow(clippy::disallowed_methods)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod history;
pub mod source;
pub mod tui;
pub mod web;
