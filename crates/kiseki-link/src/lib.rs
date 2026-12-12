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
//! * [`can_discovery`] — the CAN identifier map and node discovery
//!   (device-side state machine, frame codec).
//! * `membus` (std) — an in-memory multi-node CAN bus.
//! * `mem` (std) — in-memory loopback transports in real time.
//! * `vlink` (std) — in-memory links in a virtual-time world
//!   (`kiseki_time::World`): seeded delays and jitter, delivery as
//!   scheduled events.
//! * `socketcan_io` (with `std`, Linux only) — SocketCAN frame I/O.
//! * `serial` (feature) — [`Link`] over a serial port or pty using [`cobs`].
#![cfg_attr(not(feature = "std"), no_std)]
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

#[warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)]
pub mod can;

#[warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)]
pub mod cobs;

#[warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)]
pub mod can_discovery;

#[cfg(feature = "std")]
pub mod mem;

#[cfg(feature = "std")]
pub mod membus;

#[cfg(feature = "std")]
pub mod vlink;

#[cfg(feature = "serial")]
pub mod serial;

#[cfg(feature = "std")]
pub mod owner;

#[cfg(feature = "std")]
pub mod canlink;

#[cfg(all(feature = "std", target_os = "linux"))]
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
    /// The time source this link's waits and timestamps use: real time,
    /// except for a virtual-time link ([`vlink`]). Host code takes its
    /// [`kiseki_time::Clock`] from its links.
    fn clock(&self) -> kiseki_time::Clock {
        kiseki_time::Clock::real()
    }

    /// Receive one datagram, waiting at most `timeout`.
    fn recv_timeout(
        &mut self,
        buf: &mut [u8],
        timeout: std::time::Duration,
    ) -> Result<Option<usize>, Self::Error>;

    /// [`BlockingLink::recv_timeout`], also returning when the datagram was
    /// read from the transport. The default takes the time on return; a link
    /// read on another thread (the host relay hub) returns the instant its
    /// reader took right after the read. Clock samples use this.
    fn recv_timeout_at(
        &mut self,
        buf: &mut [u8],
        timeout: std::time::Duration,
    ) -> Result<Option<(usize, std::time::Instant)>, Self::Error> {
        Ok(self
            .recv_timeout(buf, timeout)?
            .map(|n| (n, self.clock().now())))
    }

    /// [`Link::send`], returning the instant right before the datagram was
    /// handed to the transport. The default takes it before calling `send`;
    /// a link that may first wait for a lock or write other messages (the
    /// host relay hub) takes it right before this message's own write.
    /// Clock samples use this.
    fn send_at(&mut self, msg: &[u8]) -> Result<std::time::Instant, Self::Error> {
        let t = self.clock().now();
        self.send(msg)?;
        Ok(t)
    }
}

/// Sending half of a split link.
#[cfg(feature = "std")]
pub trait LinkTx {
    /// Transport error.
    type Error;
    /// Send one datagram.
    fn send(&mut self, msg: &[u8]) -> Result<(), Self::Error>;
    /// Writes that timed out since the link opened, for links that count
    /// them (serial); `None` otherwise.
    fn tx_timeouts(&self) -> Option<u64> {
        None
    }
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
/// relay, `kiseki_host::relay`). Every host link implements it: the
/// in-memory link, [`serial::SerialLink`] and [`canlink::CanLink`] over a
/// splittable frame I/O. Each half's send is bounded by that link's own
/// timeout (serial: `SerialTx::write_timeout`, CAN: `send_timeout`).
#[cfg(feature = "std")]
pub trait SplitLink: BlockingLink {
    /// Sending half.
    type Tx: LinkTx<Error = Self::Error> + Send + 'static;
    /// Receiving half.
    type Rx: LinkRx<Error = Self::Error> + Send + 'static;
    /// Split.
    fn split(self) -> (Self::Tx, Self::Rx);
}
