// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Links: "reliable, ordered datagrams up to N bytes".
//!
//! * [`Link`] — the transport trait used by the host (and the simulator).
//! * [`can`] — a pure `no_std` codec splitting datagrams over classic 8-byte
//!   CAN frames, with loss detection and resync.
//! * [`cobs`] — a pure `no_std` codec framing datagrams on a byte stream
//!   (USB CDC-ACM, UART, pty): COBS, zero delimiters, CRC-16.
//! * `mem` (std) — in-memory loopback transports for tests.
//! * `socketcan` (feature) — Linux SocketCAN frame I/O.
//! * `serial` (feature) — [`Link`] over a serial port or pty using [`cobs`].
#![cfg_attr(not(feature = "std"), no_std)]
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

#[warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)]
pub mod can;

#[warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)]
pub mod cobs;

#[cfg(feature = "std")]
pub mod mem;

#[cfg(feature = "serial")]
pub mod serial;

#[cfg(feature = "std")]
pub mod canlink;

#[cfg(feature = "socketcan")]
pub mod socketcan_io;

/// A point-to-point datagram link (non-blocking; usable from firmware).
///
/// Semantics: datagrams of at most [`Link::mtu`] bytes are delivered whole and
/// in order, or not at all; a link that can lose data (CAN) detects it and
/// counts it, and upper layers (sequence numbers) decide what that means.
pub trait Link {
    /// Transport error.
    type Error;
    /// Maximum datagram size.
    fn mtu(&self) -> usize;
    /// Send one datagram.
    fn send(&mut self, msg: &[u8]) -> Result<(), Self::Error>;
    /// Take one received datagram into `buf` if one is complete; never blocks.
    fn try_recv(&mut self, buf: &mut [u8]) -> Result<Option<usize>, Self::Error>;
}

/// Host-side blocking extension of [`Link`].
#[cfg(feature = "std")]
pub trait BlockingLink: Link {
    /// Receive one datagram, waiting at most `timeout`.
    fn recv_timeout(
        &mut self,
        buf: &mut [u8],
        timeout: std::time::Duration,
    ) -> Result<Option<usize>, Self::Error>;
}

/// Sending half of a split link.
#[cfg(feature = "std")]
pub trait LinkTx {
    /// Transport error.
    type Error;
    /// Send one datagram.
    fn send(&mut self, msg: &[u8]) -> Result<(), Self::Error>;
}

/// Receiving half of a split link.
#[cfg(feature = "std")]
pub trait LinkRx {
    /// Transport error.
    type Error;
    /// Receive one datagram, waiting at most `timeout`.
    fn recv_timeout(
        &mut self,
        buf: &mut [u8],
        timeout: std::time::Duration,
    ) -> Result<Option<usize>, Self::Error>;
}

/// A link that splits into independent send and receive halves, so a
/// reader thread can block on receive while other threads send (the host
/// relay, `bullet_host::relay`). Implemented for the in-memory link; serial
/// and CAN links are a follow-up.
#[cfg(feature = "std")]
pub trait SplitLink: BlockingLink {
    /// Sending half.
    type Tx: LinkTx<Error = Self::Error> + Send + 'static;
    /// Receiving half.
    type Rx: LinkRx<Error = Self::Error> + Send + 'static;
    /// Split.
    fn split(self) -> (Self::Tx, Self::Rx);
}
