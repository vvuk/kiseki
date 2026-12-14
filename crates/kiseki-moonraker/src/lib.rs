// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-moonraker`: a Moonraker-compatible API in front of the Kiseki
//! daemon (`docs/moonraker-shim-proposal.md`), so that the Klipper web
//! front ends (Fluidd, Mainsail) can drive a Kiseki printer.
//!
//! It is a client of `ks-printer`, never part of it: one connection over
//! the daemon's Unix socket ([`link`]), uploads through the daemon's HTTP
//! port, and its own listener (default `127.0.0.1:7125`) serving
//! Moonraker's HTTP routes and a JSON-RPC 2.0 WebSocket ([`server`]). The
//! daemon is unchanged; everything the daemon does not publish is a
//! placeholder, listed in the proposal and in Lific K-717.
//!
//! Shape (`AGENTS.md`: no async runtime on the host):
//!
//! * `std` threads and blocking sockets, [`kiseki_httpd`] for HTTP and
//!   the WebSocket upgrade: one thread per connection, one reader thread
//!   for the daemon connection, one thread polling the G-code directory.
//! * The pure parts are separate modules and unit-tested without any
//!   socket: [`routes`] (the path to JSON-RPC name rule and the query
//!   string), [`jsonrpc`] (the envelope), [`view`] (the Klipper-shaped
//!   printer objects built from the daemon's object model), [`subs`]
//!   (per-client subscriptions and their deltas), [`script`] (G-code
//!   script splitting and the intercepted commands), [`multipart`] (the
//!   upload body), [`db`] (the key/value semantics).
//! * A client thread never waits for the daemon: a method that needs a
//!   daemon call (`gcode.run` is answered only when its motion has
//!   finished) is answered late, from the reader thread, through the
//!   connection's outbox ([`shim::Ctx::relay`]). An HTTP request has
//!   nowhere to put a late answer, so it waits on its own thread.
//!
//! Clean-room: Moonraker's own code and docs, and Klipper's status object
//! shapes, were read under a grant for this task only (user, 2026-12-13;
//! `docs/moonraker-shim-proposal.md` section 1). Nothing is copied or
//! ported: every line here is written fresh against the API this crate
//! must speak. The front ends themselves (Fluidd, Mainsail) stay
//! off-limits and have never been run against this.
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

// Only the real-time modules opt out of the `kiseki-time` rule, each
// with its reason: they are a real-time network process (real sockets,
// real threads, the system clock) that never takes part in a virtual
// world, as `kiseki-httpd` and the daemon's `server.rs` are. The pure
// modules stay under the rule, so a wait that creeps into one is caught.

pub mod db;
/// Real time: the G-code directory watcher and file modification times.
#[allow(clippy::disallowed_methods)]
pub mod files;
pub mod jsonrpc;
/// Real time: the daemon connection's reader thread and its waits.
#[allow(clippy::disallowed_methods)]
pub mod link;
pub mod methods;
pub mod multipart;
pub mod options;
pub mod routes;
pub mod script;
/// Real time: the listener, its connection threads and their timeouts.
#[allow(clippy::disallowed_methods)]
pub mod server;
/// Real time: the shim's own clock (`eventtime`, uptime, the stores).
#[allow(clippy::disallowed_methods)]
pub mod shim;
pub mod subs;
pub mod view;

pub use options::Options;
pub use shim::Shim;

/// The Moonraker API version this shim answers with (`server.info`).
pub const API_VERSION: [u32; 3] = [1, 5, 0];

/// The version reported as `moonraker_version`: this crate's version with
/// a mark that it is not Moonraker.
pub fn version() -> String {
    format!("ks-moonraker-{}", env!("CARGO_PKG_VERSION"))
}
