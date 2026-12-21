// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The USB link's HAL-independent half, shared by the STM32 and RP2040
//! images: the device identity (ids, strings, packet size), the session
//! flag for the status LED, and the transmit path (datagram -> one COBS
//! frame -> 64-byte packets). The receive loops stay per crate: their
//! session models differ (the STM32 ends a session on DTR and watches the
//! 1200-baud bootloader touch; the RP2040 has no VBUS sensing, so a bus
//! suspend ends the session too, `kiseki_fw_support::usb_session`).
//!
//! Shared source: `kiseki-fw-rp` includes this file by `#[path]` (an edit
//! here must build there too: `scripts/check-fw.sh eddy-usb`).

use crate::outbox::{TX_MESSAGE, TxChannel};
use core::sync::atomic::{AtomicBool, Ordering};
use embassy_futures::select::{Either, select};
use embassy_usb::class::cdc_acm::Sender;
use embassy_usb::driver::Driver;
use kiseki_link::cobs;

/// USB vendor id: pid.codes (0x1209). PLACEHOLDER: together with
/// [`USB_PID`] this is pid.codes' shared test id, for private testing only;
/// a real id is tracked by bean blt-pq1s.
#[cfg(not(can_bridge))]
const USB_VID: u16 = 0x1209;
/// USB product id: pid.codes test PID 0x0001. PLACEHOLDER, see [`USB_VID`].
#[cfg(not(can_bridge))]
const USB_PID: u16 = 0x0001;
/// A CAN bridge image (`cfg(can_bridge)`) presents 1d50:606f, an id in the
/// kernel's gs_usb table, so gs_usb binds its interface 0 with no udev rule
/// (user decision 2026-12-08). The
/// strings stay Kiseki's: the host tells a Kiseki bridge by them.
#[cfg(can_bridge)]
const USB_VID: u16 = 0x1d50;
/// See [`USB_VID`].
#[cfg(can_bridge)]
const USB_PID: u16 = 0x606f;

/// Full-speed bulk packet size.
pub const PACKET: usize = 64;

/// The device's USB identity: ids, strings, the device id as the serial
/// number, so /dev/serial/by-id shows `usb-Kiseki_Kiseki_device_<id>-if00`
/// (what the printer config's `link "usb" id=` finds). The host identifies
/// Kiseki boards by the strings, never by VID:PID.
pub fn usb_config(device_id: &kiseki_proto::DeviceId) -> embassy_usb::Config<'_> {
    let mut config = embassy_usb::Config::new(USB_VID, USB_PID);
    config.manufacturer = Some("Kiseki");
    config.product = Some("Kiseki device");
    config.serial_number = Some(device_id.as_str());
    config.max_power = 100;
    config.max_packet_size_0 = 64;
    config
}

/// A host has the port open (DTR up), for the status LED. Written by the
/// crate's receive loop (thread mode, the only writer: no
/// read-modify-write on the M0+).
pub static SESSION: AtomicBool = AtomicBool::new(false);

/// Whether a host has the serial port open (DTR up).
pub fn session_open() -> bool {
    SESSION.load(Ordering::Relaxed)
}

/// Transmit loop: frames queued datagrams onto the IN endpoint.
pub async fn tx_loop<'d, D: Driver<'d>>(mut tx: Sender<'d, D>, ch: &TxChannel) -> ! {
    let mut frame = [0u8; cobs::max_frame_len(TX_MESSAGE)];
    loop {
        tx.wait_connection().await;
        loop {
            let d = crate::outbox::receive(ch).await;
            // No await since the receive: the datagram belongs to this session.
            let session = crate::outbox::session();
            let msg = d.bytes();
            let Ok(n) = cobs::encode(msg, &mut frame) else {
                continue;
            };
            // A host that closed the port without unplugging stops reading
            // (the IN endpoint NAKs): the write would finish only in the
            // next session. Its end drops the datagram mid-write instead.
            // The session is looked at first on every poll, so a datagram
            // of an ended session puts no packet on the new one's bus.
            match select(
                crate::outbox::session_ended(session),
                write_frame(&mut tx, frame.get(..n).unwrap_or(&[])),
            )
            .await
            {
                Either::Second(Ok(())) | Either::First(()) => {}
                Either::Second(Err(_)) => {
                    // Disconnect or bus reset: the session is over. Drop
                    // what is queued for it and end a receive loop's wait
                    // for room (it then stops the old session's motion).
                    crate::outbox::end_session(ch);
                    break;
                }
            }
        }
    }
}

/// Write one frame as full packets plus a short (possibly empty) last one,
/// so the host sees the transfer end and hands the bytes up immediately.
async fn write_frame<'d, D: Driver<'d>>(
    tx: &mut Sender<'d, D>,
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
