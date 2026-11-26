// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The USB link: CDC-ACM serial carrying the `bullet_link::cobs` stream
//! framing, feeding `bullet_fw_core::Device`.
//!
//! Two futures share one outgoing [`Channel`] of datagrams:
//! * [`rx_loop`] owns the device: USB packets -> frame decoder ->
//!   `Device::handle`; `Device::poll` runs after every packet and at least
//!   every [`POLL_PERIOD_US`]. Replies go into the channel.
//! * [`tx_loop`] encodes each datagram as one frame and writes it in 64-byte
//!   packets. If the host stops reading, the channel fills and the device
//!   counts dropped messages (`Counters::tx_dropped`) instead of blocking.

use crate::hal::BoardHal;
use bullet_fw_core::{Device, Outbox, OutboxFull};
use bullet_link::cobs::{self, Decoder};
use bullet_proto::MIN_LINK_MESSAGE;
use defmt::{debug, info, warn};
use embassy_futures::select::{Either3, select3};
use embassy_stm32::peripherals::USB;
use embassy_stm32::usb::Driver;
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::Timer;
use embassy_usb::class::cdc_acm::{ControlChanged, LineCoding, Receiver, Sender};

/// Full-speed bulk packet size.
pub const PACKET: usize = 64;

/// Largest message the device accepts on this link (header + body),
/// reported at Identify as `max_message`. Above CAN's 255 so batched or
/// variable-size messages (segment batches, dynamic calls) have room, small
/// against the G0B1's 144 KiB RAM: the only buffer it sizes is the frame
/// decoder (~520 bytes). Raise it when a message needs more.
pub const MAX_MESSAGE: usize = 512;

/// Largest datagram the device sends. Every device -> host message is
/// fixed-size and fits [`MIN_LINK_MESSAGE`] (unit-tested in bullet-proto).
pub const TX_MESSAGE: usize = MIN_LINK_MESSAGE;

/// Outgoing datagrams buffered while USB is busy.
pub const TX_SLOTS: usize = 8;

/// Upper bound between two `Device::poll` calls when no packets arrive.
/// Nothing time-critical runs from `poll` yet (no motion, pins or sensors);
/// the motion interrupt (blt-dram) will not depend on it.
pub const POLL_PERIOD_US: u64 = 1000;

/// Motors, queue depth and pin-schedule slots of this build: none yet.
pub type BulletDevice = Device<BoardHal, 0, 2, 0>;

/// One outgoing datagram.
#[derive(Clone, Copy)]
pub struct Datagram {
    len: u8,
    buf: [u8; TX_MESSAGE],
}

/// Outgoing queue shared by the two loops.
pub type TxChannel = Channel<NoopRawMutex, Datagram, TX_SLOTS>;

/// [`Outbox`] that encodes into a staging datagram and queues it on commit.
struct ChannelOutbox<'a> {
    ch: &'a TxChannel,
    staging: Datagram,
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
        // Cannot fail: grant checked for space and nothing else sends.
        let _ = self.ch.try_send(self.staging);
    }
}

/// Called whenever the host changes the line coding or DTR/RTS. Returns
/// true when DTR changed, i.e. a host session opened or closed the port.
///
/// Hook for the reboot-to-bootloader convention (blt-0fv4): a host that
/// opens the port at 1200 baud and drops DTR asks for the bootloader. Bullet
/// ignores line coding otherwise (the bytes go over USB at USB speed).
fn on_line_state(coding: LineCoding, dtr: bool, rts: bool, last_dtr: &mut bool) -> bool {
    debug!(
        "line coding {} baud, dtr {}, rts {}",
        coding.data_rate(),
        dtr,
        rts
    );
    core::mem::replace(last_dtr, dtr) != dtr
}

/// Start a new host session: forget partial input and replies queued for
/// the previous one (its sequence numbers could match the new session's).
fn new_session<const N: usize>(dec: &mut Decoder<N>, ch: &TxChannel) {
    dec.reset();
    ch.clear();
}

/// Receive loop: owns the device.
pub async fn rx_loop<'d>(
    mut rx: Receiver<'d, Driver<'d, USB>>,
    ctl: ControlChanged<'d>,
    device: &mut BulletDevice,
    ch: &TxChannel,
) -> ! {
    let mut dec: Decoder<{ cobs::decoder_capacity(MAX_MESSAGE) }> = Decoder::new(MAX_MESSAGE);
    let mut out = ChannelOutbox {
        ch,
        staging: Datagram {
            len: 0,
            buf: [0; TX_MESSAGE],
        },
    };
    let mut pkt = [0u8; PACKET];
    let mut frame_errors: u32 = 0;
    let mut last_dtr = false;
    loop {
        rx.wait_connection().await;
        info!("USB configured");
        new_session(&mut dec, ch);
        loop {
            match select3(
                rx.read_packet(&mut pkt),
                Timer::after_micros(POLL_PERIOD_US),
                ctl.control_changed(),
            )
            .await
            {
                Either3::First(Ok(n)) => {
                    for &b in pkt.get(..n).unwrap_or(&[]) {
                        match dec.push(b) {
                            Some(Ok(msg)) => device.handle(msg, &mut out),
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
                Either3::First(Err(_)) => {
                    info!("USB disconnected");
                    new_session(&mut dec, ch);
                    last_dtr = false;
                    break;
                }
                Either3::Second(()) => {}
                Either3::Third(()) => {
                    if on_line_state(rx.line_coding(), ctl.dtr(), ctl.rts(), &mut last_dtr) {
                        new_session(&mut dec, ch);
                    }
                }
            }
            device.poll(&mut out);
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
