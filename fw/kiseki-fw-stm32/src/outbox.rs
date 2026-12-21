// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Outgoing datagrams, shared by every link: thread mode alone (L, ksk-dhie
//! step 3: the receive tasks, the bus and eddy probe tasks, and `link_work`,
//! which pumps what the motion interrupt put in fw-core's transmit ring)
//! commits replies and Credit/Fault messages into [`TxChannel`]; the
//! link's transmit task drains it. If the link stops draining, the channel fills and the device
//! counts dropped messages (`Counters::tx_dropped`) instead of blocking.
//!
//! Replies are never dropped (ksk-t9n3, hardware 2026-11-29): topics
//! (`Outbox::grant_topic`: Credits, faults, reports) leave the last
//! [`REPLY_RESERVE`] slots free, and every task that answers a request
//! waits for a free slot first ([`wait_room`]); between that check and
//! the reply no other task runs (cooperative), and the motion interrupt
//! never touches this queue. Refused topics are retried (Credit, fault records) or periodic.
//! The wait ends early when the host session ends ([`end_session`]): the
//! queue is cleared and the old session's requests are dropped, so a new
//! session never receives an old reply (review round 4, major 1).
//!
//! Shared source: `kiseki-fw-rp` includes this file by `#[path]` (an edit
//! here must build there too: `scripts/check-fw.sh eddy-usb`).

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use kiseki_fw_core::{Outbox, OutboxFull, REPLY_RESERVE, STREAM_QUEUED_MAX};
use kiseki_proto::MIN_LINK_MESSAGE;

/// Largest datagram the device sends. Every device -> host message is
/// fixed-size and fits [`MIN_LINK_MESSAGE`] (unit-tested in kiseki-proto).
pub const TX_MESSAGE: usize = MIN_LINK_MESSAGE;

/// Largest message the device accepts on a stream link (USB CDC-ACM and
/// the UART link; header + body), reported at Identify as `max_message`.
/// Above CAN's 255 so batched or variable-size messages (segment batches,
/// dynamic calls) have room, small against the G0B1's 144 KiB RAM: the
/// only buffer it sizes is each link's frame decoder (~520 bytes). Raise
/// it when a message needs more. The CAN link's bound is its own
/// (`can_link::MAX_MESSAGE`), so a CAN image never reads this.
#[cfg(any(link_usb, link_uart))]
pub const MAX_MESSAGE: usize = 512;

/// Outgoing datagrams buffered while the link is busy.
pub const TX_SLOTS: usize = 8;
const _: () = assert!(TX_SLOTS > REPLY_RESERVE + 1);

/// Tasks that may wait for room at once: USB, UART or CAN receive loop, USB
/// transmit loop (session end), driver bus, socket lines, eddy probe. More only
/// cost a wake-all.
const WAITERS: usize = 6;

/// Session number and waiters of [`crate::motion::TX`], the one transmit
/// channel (every link and task shares it).
static ROOM: kiseki_fw_support::tx_room::TxRoom<CriticalSectionRawMutex, WAITERS> =
    kiseki_fw_support::tx_room::TxRoom::new();

pub use kiseki_fw_support::tx_room::SessionEnded;

/// The current host session number (bumped by [`end_session`]).
pub fn session() -> u32 {
    ROOM.session()
}

/// The host session ended (USB port closed, disconnect, bus reset; CAN node
/// id forgotten): drop every queued datagram, start a new session number
/// and wake every task waiting for room (their waits end with
/// [`SessionEnded`]). Nested critical sections are fine, so this may run
/// inside the device lock. Never on the UART link (no session end).
#[cfg_attr(link_uart, allow(dead_code))]
pub fn end_session(ch: &TxChannel) {
    ROOM.end_session(|| ch.clear());
}

/// Take the next datagram (the link's transmit task); wakes the waiters.
pub async fn receive(ch: &TxChannel) -> Datagram {
    let d = ch.receive().await;
    ROOM.room_freed();
    d
}

/// Take a datagram if one is queued (the link's transmit task).
#[cfg(link_can)]
pub fn try_receive(ch: &TxChannel) -> Option<Datagram> {
    let d = ch.try_receive().ok();
    if d.is_some() {
        ROOM.room_freed();
    }
    d
}

#[inline(never)]
fn poll_room(
    ch: &TxChannel,
    start: u32,
    cx: &mut core::task::Context<'_>,
) -> core::task::Poll<Result<(), SessionEnded>> {
    ROOM.poll_room(start, || ch.is_full(), cx)
}

/// Wait until `ch` has a free slot (woken by the transmit task, no
/// polling timer). A task calls this before it handles a request whose
/// reply goes into `ch`, so the reply is never dropped; while it waits,
/// the host's requests back up on the link (USB NAKs the OUT endpoint).
/// Ends with [`SessionEnded`] if the host session ends meanwhile: the
/// request belongs to the old session and is dropped.
pub async fn wait_room(ch: &TxChannel) -> Result<(), SessionEnded> {
    let start = session();
    core::future::poll_fn(|cx| poll_room(ch, start, cx)).await
}

/// Ready once the session is no longer `start` (the transmit task drops a
/// datagram it took for an ended session, also mid-write).
#[cfg(link_usb)]
pub async fn session_ended(start: u32) {
    core::future::poll_fn(|cx| ROOM.poll_session_ended(start, cx)).await
}

/// One outgoing datagram.
#[derive(Clone, Copy)]
pub struct Datagram {
    len: u8,
    buf: [u8; TX_MESSAGE],
}

impl Datagram {
    /// The datagram's bytes.
    pub fn bytes(&self) -> &[u8] {
        self.buf.get(..usize::from(self.len)).unwrap_or(&[])
    }
}

/// Outgoing queue: filled in thread mode only (the link, bus and eddy probe
/// tasks, and `motion::link_work` pumping the motion interrupt's ring).
pub type TxChannel = Channel<CriticalSectionRawMutex, Datagram, TX_SLOTS>;

/// [`Outbox`] that encodes into a staging datagram and queues it on commit.
/// The staging buffer is created (zeroed) on the first `grant` only: a
/// pump builds one of these and often sends nothing (ksk-ta0q: the
/// 64-byte clear used to be paid every motion tick).
pub struct ChannelOutbox<'a> {
    ch: &'a TxChannel,
    staging: Option<Datagram>,
}

impl<'a> ChannelOutbox<'a> {
    /// Outbox onto `ch`.
    pub fn new(ch: &'a TxChannel) -> Self {
        Self { ch, staging: None }
    }
}

impl Outbox for ChannelOutbox<'_> {
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull> {
        if self.ch.is_full() {
            return Err(OutboxFull);
        }
        let d = self.staging.get_or_insert(Datagram {
            len: 0,
            buf: [0; TX_MESSAGE],
        });
        Ok(&mut d.buf)
    }

    fn grant_topic(&mut self) -> Result<&mut [u8], OutboxFull> {
        if self.ch.free_capacity() <= REPLY_RESERVE {
            return Err(OutboxFull);
        }
        self.grant()
    }

    fn grant_stream(&mut self) -> Result<&mut [u8], OutboxFull> {
        // A stream's batch only into an empty queue (ksk-dq4h): at most one
        // batch queued here (the CAN path holds two more: the datagram it
        // frames and the one it took next), so every other topic finds a
        // slot whatever the stream and the link's drain rate.
        if self.ch.len() > STREAM_QUEUED_MAX {
            return Err(OutboxFull);
        }
        self.grant_topic()
    }

    fn commit(&mut self, len: usize) {
        if let Some(d) = self.staging.as_mut() {
            d.len = len.min(TX_MESSAGE) as u8;
            // Cannot fail: grant checked for space, and both senders run
            // with the device locked (a critical section), so nothing
            // sends between.
            let _ = self.ch.try_send(*d);
        }
    }
}
