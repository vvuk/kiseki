// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-monitor`: the monitor's library (`docs/monitor.md`,
//! `docs/monitor-in-daemon-proposal.md`). The daemon runs the feed
//! in-process and serves it on its TCP port; `kiseki-cli monitor` is the
//! terminal client; `kiseki-printer replay` serves a recording. Nothing
//! here reads the host's machine: the host only writes counters.
//!
//! * [`history`]: history of a stream, full rate then decimated, line-first
//!   entries, bounded by counts or a byte budget.
//! * [`feed`]: the WebSocket feed, the range reply and the hub, for a host
//!   that serves HTTP itself (no static files).
//! * [`recording`]: gzip recordings and replay pacing.
#![forbid(unsafe_code)]
// A real-time tool outside the host: it never runs in a virtual world,
// so it reads the system clock, sleeps and spawns threads directly.
#![allow(clippy::disallowed_methods)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod feed;
pub mod history;
pub mod recording;
