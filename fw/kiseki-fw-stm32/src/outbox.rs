// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Outgoing datagrams, shared by every link: the device (USB receive task,
//! CAN receive task, driver bus task, motion interrupt) commits replies and
//! Credit/Fault messages into [`TxChannel`]; the link's transmit task
//! drains it. If the link stops draining, the channel fills and the device
//! counts dropped messages (`Counters::tx_dropped`) instead of blocking.
//!
//! Replies are never dropped (ksk-t9n3, hardware 2026-11-29): topics
//! (`Outbox::grant_topic`: Credits, faults, reports) leave the last
//! [`REPLY_RESERVE`] slots free, and every task that answers a request
//! waits for a free slot first ([`wait_room`]); between that check and
//! the reply nothing but the motion interrupt runs, and it sends topics
//! only. Refused topics are retried (Credit, fault records) or periodic.

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use kiseki_fw_core::{Outbox, OutboxFull, REPLY_RESERVE};
use kiseki_proto::MIN_LINK_MESSAGE;

/// Largest datagram the device sends. Every device -> host message is
/// fixed-size and fits [`MIN_LINK_MESSAGE`] (unit-tested in kiseki-proto).
pub const TX_MESSAGE: usize = MIN_LINK_MESSAGE;

/// Outgoing datagrams buffered while the link is busy.
pub const TX_SLOTS: usize = 8;
const _: () = assert!(TX_SLOTS > REPLY_RESERVE + 1);

/// How often a task waiting for a free transmit slot looks again.
const ROOM_POLL: embassy_time::Duration = embassy_time::Duration::from_micros(50);

/// Wait until `ch` has a free slot (the link's transmit task drains it).
/// A task calls this before it handles a request whose reply goes into
/// `ch`, so the reply is never dropped; while it waits, the host's
/// requests back up on the link (USB NAKs the OUT endpoint).
pub async fn wait_room(ch: &TxChannel) {
    while ch.is_full() {
        embassy_time::Timer::after(ROOM_POLL).await;
    }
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

/// Outgoing queue: filled from the link and bus tasks and the motion interrupt.
pub type TxChannel = Channel<CriticalSectionRawMutex, Datagram, TX_SLOTS>;

/// [`Outbox`] that encodes into a staging datagram and queues it on commit.
/// The staging buffer is created (zeroed) on the first `grant` only: the
/// motion interrupt builds one of these every tick and most ticks send
/// nothing (ksk-ta0q: the 64-byte clear was paid every tick).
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
