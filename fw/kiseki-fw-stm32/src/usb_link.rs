// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The USB link: CDC-ACM serial carrying the `kiseki_link::cobs` stream
//! framing, feeding `kiseki_fw_core::Device`.
//!
//! * [`rx_loop`]: USB packets -> frame decoder -> `Device::handle` on the
//!   shared device (`motion::with_device`). Replies go into the outgoing
//!   channel; `Device::poll` runs in the motion interrupt, not here.
//! * [`tx_loop`] encodes each datagram from the channel (replies and the
//!   interrupt's Credit/Fault messages) as one frame and writes it in 64-byte
//!   packets. If the host stops reading, the channel fills and the device
//!   counts dropped messages (`Counters::tx_dropped`) instead of blocking.

use crate::{boot, motion};
use core::sync::atomic::{AtomicBool, Ordering};
use defmt::{debug, info, warn};
use embassy_futures::select::{Either, select};
use embassy_stm32::peripherals::USB;
use embassy_stm32::usb::Driver;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_usb::class::cdc_acm::{ControlChanged, LineCoding, Receiver, Sender};
use kiseki_fw_core::{Outbox, OutboxFull};
use kiseki_fw_support::boot::{LineEvent, TouchDetector};
use kiseki_link::cobs::{self, Decoder};
use kiseki_proto::MIN_LINK_MESSAGE;

/// A host has the port open (DTR up), for the status LED.
static SESSION: AtomicBool = AtomicBool::new(false);

/// Whether a host has the serial port open (DTR up).
pub fn session_open() -> bool {
    SESSION.load(Ordering::Relaxed)
}

/// Full-speed bulk packet size.
pub const PACKET: usize = 64;

/// Largest message the device accepts on this link (header + body),
/// reported at Identify as `max_message`. Above CAN's 255 so batched or
/// variable-size messages (segment batches, dynamic calls) have room, small
/// against the G0B1's 144 KiB RAM: the only buffer it sizes is the frame
/// decoder (~520 bytes). Raise it when a message needs more.
pub const MAX_MESSAGE: usize = 512;

/// Largest datagram the device sends. Every device -> host message is
/// fixed-size and fits [`MIN_LINK_MESSAGE`] (unit-tested in kiseki-proto).
pub const TX_MESSAGE: usize = MIN_LINK_MESSAGE;

/// Outgoing datagrams buffered while USB is busy.
pub const TX_SLOTS: usize = 8;

/// One outgoing datagram.
#[derive(Clone, Copy)]
pub struct Datagram {
    len: u8,
    buf: [u8; TX_MESSAGE],
}

/// Outgoing queue: filled from the USB task and the motion interrupt.
pub type TxChannel = Channel<CriticalSectionRawMutex, Datagram, TX_SLOTS>;

/// [`Outbox`] that encodes into a staging datagram and queues it on commit.
pub struct ChannelOutbox<'a> {
    ch: &'a TxChannel,
    staging: Datagram,
}

impl<'a> ChannelOutbox<'a> {
    /// Outbox onto `ch`.
    pub fn new(ch: &'a TxChannel) -> Self {
        Self {
            ch,
            staging: Datagram {
                len: 0,
                buf: [0; TX_MESSAGE],
            },
        }
    }
}

impl Outbox for ChannelOutbox<'_> {
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull> {
        if self.ch.is_full() {
            return Err(OutboxFull);
        }
        Ok(&mut self.staging.buf)
    }

    fn commit(&mut self, len: usize) {
        self.staging.len = len.min(TX_MESSAGE) as u8;
        // Cannot fail: grant checked for space, and both senders run with
        // the device locked (a critical section), so nothing sends between.
        let _ = self.ch.try_send(self.staging);
    }
}

/// Called whenever the host changes the line coding or DTR/RTS.
///
/// Kiseki ignores the line coding (the bytes go over USB at USB speed)
/// except for the 1200-baud touch: DTR falling while the line coding is 1200
/// baud asks for the bootloader (`kiseki_fw_support::boot`, blt-0fv4).
fn on_line_state(coding: LineCoding, dtr: bool, rts: bool, touch: &mut TouchDetector) -> LineEvent {
    debug!(
        "line coding {} baud, dtr {}, rts {}",
        coding.data_rate(),
        dtr,
        rts
    );
    touch.update(coding.data_rate(), dtr)
}

/// Start a new host session (USB configured, bus reset/unplug, DTR
/// change): forget partial input and replies queued for the previous one
/// (its sequence numbers could match the new session's) and stop the old
/// session's motion.
fn new_session<const N: usize>(dec: &mut Decoder<N>, ch: &TxChannel) {
    dec.reset();
    ch.clear();
    // A driver transaction of the old session must not answer the new one.
    // The host of the old session is gone: stop its motion now (drivers
    // stay enabled; fw-core's host-loss timer, run from the motion
    // interrupt, releases them if no host speaks within the timeout).
    motion::with_device(|d| {
        d.cancel_driver_job();
        d.host_link_lost();
    });
}

/// Receive loop: feeds the shared device.
pub async fn rx_loop<'d>(
    mut rx: Receiver<'d, Driver<'d, USB>>,
    ctl: ControlChanged<'d>,
    ch: &'static TxChannel,
) -> ! {
    let mut dec: Decoder<{ cobs::decoder_capacity(MAX_MESSAGE) }> = Decoder::new(MAX_MESSAGE);
    let mut out = ChannelOutbox::new(ch);
    let mut pkt = [0u8; PACKET];
    let mut frame_errors: u32 = 0;
    let mut touch = TouchDetector::new();
    loop {
        rx.wait_connection().await;
        info!("USB configured");
        new_session(&mut dec, ch);
        loop {
            match select(rx.read_packet(&mut pkt), ctl.control_changed()).await {
                Either::First(Ok(n)) => {
                    for &b in pkt.get(..n).unwrap_or(&[]) {
                        match dec.push(b) {
                            Some(Ok(msg)) => {
                                motion::with_device(|d| d.handle(msg, &mut out));
                            }
                            Some(Err(e)) => {
                                frame_errors = frame_errors.wrapping_add(1);
                                warn!(
                                    "dropped frame: {} ({} so far)",
                                    defmt::Debug2Format(&e),
                                    frame_errors
                                );
                            }
                            None => {}
                        }
                    }
                }
                Either::First(Err(_)) => {
                    info!("USB disconnected");
                    SESSION.store(false, Ordering::Relaxed);
                    new_session(&mut dec, ch);
                    touch.reset();
                    break;
                }
                Either::Second(()) => {
                    let dtr = ctl.dtr();
                    SESSION.store(dtr, Ordering::Relaxed);
                    let ev = on_line_state(rx.line_coding(), dtr, ctl.rts(), &mut touch);
                    if ev.session_changed {
                        new_session(&mut dec, ch);
                    }
                    if ev.bootloader_request {
                        boot::reboot_to_bootloader();
                    }
                }
            }
        }
    }
}

/// Transmit loop: frames queued datagrams onto the IN endpoint.
pub async fn tx_loop<'d>(mut tx: Sender<'d, Driver<'d, USB>>, ch: &TxChannel) -> ! {
    let mut frame = [0u8; cobs::max_frame_len(TX_MESSAGE)];
    loop {
        tx.wait_connection().await;
        loop {
            let d = ch.receive().await;
            let msg = d.buf.get(..usize::from(d.len)).unwrap_or(&[]);
            let Ok(n) = cobs::encode(msg, &mut frame) else {
                continue;
            };
            if write_frame(&mut tx, frame.get(..n).unwrap_or(&[]))
                .await
                .is_err()
            {
                break;
            }
        }
    }
}

/// Write one frame as full packets plus a short (possibly empty) last one,
/// so the host sees the transfer end and hands the bytes up immediately.
async fn write_frame<'d>(
    tx: &mut Sender<'d, Driver<'d, USB>>,
    frame: &[u8],
) -> Result<(), embassy_usb::driver::EndpointError> {
    for chunk in frame.chunks(PACKET) {
        tx.write_packet(chunk).await?;
    }
    if frame.len().is_multiple_of(PACKET) {
        tx.write_packet(&[]).await?;
    }
    Ok(())
}
