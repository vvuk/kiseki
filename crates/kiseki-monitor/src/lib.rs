// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-monitor`: a live view of a Kiseki host's telemetry tap
//! (`docs/monitor.md`), as a library and, for now, a binary on top of it.
//! The host only writes counters; everything here (history, charts, the web
//! feed) costs the host nothing but the sampler's copy.
//!
//! * [`history`]: history of a stream, full rate then decimated, line-first
//!   entries, bounded by counts or a byte budget.
//! * [`feed`]: the WebSocket feed, the range reply and the hub, for a host
//!   that serves HTTP itself (no static files).
//! * [`recording`]: gzip recordings and replay pacing.
//! * [`source`]: the live tap (reconnecting), or a recording replayed
//!   through the same path (the binary).
//! * [`tui`]: the terminal UI (ratatui) (the binary).
//! * [`web`]: the binary's `--web`: the feed plus static files.
#![forbid(unsafe_code)]
// A real-time tool outside the host: it never runs in a virtual world,
// so it reads the system clock, sleeps and spawns threads directly.
#![allow(clippy::disallowed_methods)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod feed;
pub mod history;
pub mod recording;
pub mod source;
pub mod tui;
pub mod web;
