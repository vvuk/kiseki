// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The USB link: CDC-ACM serial carrying the `kiseki_link::cobs` stream
//! framing, feeding the link context (`kiseki_fw_core::LinkCtx`).
//!
//! * [`rx_loop`]: USB packets -> frame decoder -> `LinkCtx::handle` on the
//!   link side (`motion::with_link`). Replies go into the outgoing
//!   channel; `MotionCtx::tick` runs in the motion interrupt, not here. A
//!   request is handled only with a transmit slot free
//!   (`outbox::wait_room`), so its reply is never dropped.
//! * [`tx_loop`] encodes each datagram from the channel (replies and the
//!   interrupt's Credit/Fault messages) as one frame and writes it in 64-byte
//!   packets. If the host stops reading, the channel fills: topics are
//!   refused and counted (`Counters::tx_dropped`) and the receive loop
//!   stops taking requests until a slot is free.

use crate::outbox::{ChannelOutbox, TX_MESSAGE, TxChannel};
use crate::{boot, motion};
use core::sync::atomic::{AtomicBool, Ordering};
use defmt::{debug, info, warn};
use embassy_futures::join::join3;
use embassy_futures::select::{Either, select};
use embassy_stm32::{Peri, usb};
use embassy_usb::class::cdc_acm::{CdcAcmClass, State};
use embassy_usb::class::cdc_acm::{ControlChanged, LineCoding, Receiver, Sender};
use embassy_usb::driver::Driver;
use kiseki_fw_support::boot::{LineEvent, TouchDetector};
use kiseki_link::cobs::{self, Decoder};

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
/// (user decision 2026-12-08, docs/can-bridge-proposal.md decision 2). The
/// strings stay Kiseki's: the host tells a Kiseki bridge by them.
#[cfg(can_bridge)]
const USB_VID: u16 = 0x1d50;
/// See [`USB_VID`].
#[cfg(can_bridge)]
const USB_PID: u16 = 0x606f;

/// Bring up the USB device (the chip's driver, `chip::usb_driver`) and
/// run the link forever.
///
/// CDC-ACM; strings identify the board; the device id is the serial
/// number, so /dev/serial/by-id shows `usb-Kiseki_Kiseki_device_<id>-if00`
/// (what the printer config's `link "usb" id=` finds). A CAN bridge image
/// puts the gs_usb interface first (interface 0, `can_bridge.rs`), so its
/// tty is `...-if01`, and runs the bridge's tasks beside the link's.
pub async fn run(
    periph: Peri<'static, crate::chip::UsbPeriph>,
    dp: Peri<'static, impl usb::DpPin<crate::chip::UsbPeriph>>,
    dm: Peri<'static, impl usb::DmPin<crate::chip::UsbPeriph>>,
    device_id: &kiseki_proto::DeviceId,
    #[cfg(can_bridge)] bridge: &core::cell::RefCell<crate::can_bridge::Bridge>,
) {
    // OUT packet staging for cores that need it (`chip::USB_EP_OUT_BYTES`).
    let mut ep_out = [0u8; crate::chip::USB_EP_OUT_BYTES];
    let driver = crate::chip::usb_driver(periph, dp, dm, &mut ep_out);
    let mut usb_config = embassy_usb::Config::new(USB_VID, USB_PID);
    usb_config.manufacturer = Some("Kiseki");
    usb_config.product = Some("Kiseki device");
    usb_config.serial_number = Some(device_id.as_str());
    usb_config.max_power = 100;
    usb_config.max_packet_size_0 = 64;

    let mut config_descriptor = [0u8; 256];
    let mut bos_descriptor = [0u8; 256];
    let mut control_buf = [0u8; 64];
    let mut state = State::new();
    let mut reset = BusReset;
    #[cfg(can_bridge)]
    let mut gs_ep0 = crate::can_bridge::Ep0(bridge);
    let mut builder = embassy_usb::Builder::new(
        driver,
        usb_config,
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    builder.handler(&mut reset);
    // The gs_usb interface before CDC-ACM: interface 0, endpoints 0x81 and
    // 0x02 (CDC then takes 0x82, 0x01, 0x83).
    #[cfg(can_bridge)]
    let (gs_in, gs_out) = crate::can_bridge::interface(&mut builder);
    #[cfg(can_bridge)]
    builder.handler(&mut gs_ep0);
    let class = CdcAcmClass::new(&mut builder, &mut state, PACKET as u16);
    let mut usb = builder.build();
    let (tx, rx, ctl) = class.split_with_control();
    let link = join3(
        usb.run(),
        rx_loop(rx, ctl, &motion::TX),
        tx_loop(tx, &motion::TX),
    );
    #[cfg(can_bridge)]
    embassy_futures::join::join(
        link,
        crate::can_bridge::run::<crate::chip::UsbDriver<'_>>(bridge, gs_in, gs_out),
    )
    .await;
    #[cfg(not(can_bridge))]
    link.await;
}

/// The USB stack's bus-reset callback: the chip stops the IN transfers the
/// reset interrupted (`chip::usb_bus_reset`; on the OTG core the driver
/// leaves them enabled and the transmit task would wait for them forever,
/// ksk-1kvk). Runs in the USB task after the driver reconfigured the
/// endpoints, before the host configures the device again.
struct BusReset;

impl embassy_usb::Handler for BusReset {
    fn reset(&mut self) {
        crate::chip::usb_bus_reset();
    }
}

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
    if dec.partial() {
        // Thread mode is the only writer (no RMW on the M0+).
        let n = crate::sites::RX_RESET.load(Ordering::Relaxed);
        crate::sites::RX_RESET.store(n.wrapping_add(1), Ordering::Relaxed);
    }
    dec.reset();
    let _ = ch;
    // A driver transaction of the old session must not answer the new one.
    // The host of the old session is gone: stop its motion now (drivers
    // stay enabled; fw-core's host-loss timer, run from the motion
    // interrupt, releases them if no host speaks within the timeout).
    // Then what M and H still answer for the old session is dropped,
    // queued datagrams too, waiters woken, and the transmit task drops the
    // one it is writing (`motion::end_session`, `outbox::end_session`).
    motion::end_session(crate::sites::Site::UsbHandle, |l| {
        l.ctx.cancel_driver_job();
        l.ctx.cancel_eddy_probe_job();
        l.ctx.host_link_lost(&mut l.hal);
    });
}

/// DTR/RTS or the line coding changed: the LED's session flag, the
/// bootloader touch; true if the host session changed (DTR edge).
fn line_changed<'d, D: Driver<'d>>(
    rx: &Receiver<'d, D>,
    ctl: &ControlChanged<'d>,
    touch: &mut TouchDetector,
) -> bool {
    let dtr = ctl.dtr();
    SESSION.store(dtr, Ordering::Relaxed);
    let ev = on_line_state(rx.line_coding(), dtr, ctl.rts(), touch);
    if ev.bootloader_request {
        boot::reboot_to_bootloader();
    }
    if ev.session_changed {
        // At info, so a capture shows whether a host's port open reached
        // the device (ksk-1kvk).
        info!("USB host session: dtr {}", dtr);
    }
    ev.session_changed
}

/// Wait for a free transmit slot, watching the line state meanwhile.
/// False if the session ended first: a DTR edge (port closed or reopened)
/// seen here, or a disconnect or bus reset the transmit task saw
/// (`outbox::end_session` from [`tx_loop`]). The caller then runs
/// [`new_session`] at once (old motion stopped, queue cleared).
async fn room_or_session_end<'d, D: Driver<'d>>(
    rx: &Receiver<'d, D>,
    ctl: &ControlChanged<'d>,
    ch: &TxChannel,
    touch: &mut TouchDetector,
) -> bool {
    if !ch.is_full() {
        return true;
    }
    loop {
        match select(crate::outbox::wait_room(ch), ctl.control_changed()).await {
            Either::First(r) => return r.is_ok(),
            Either::Second(()) => {
                if line_changed(rx, ctl, touch) {
                    return false;
                }
            }
        }
    }
}

/// Receive loop: feeds the shared device.
pub async fn rx_loop<'d, D: Driver<'d>>(
    mut rx: Receiver<'d, D>,
    ctl: ControlChanged<'d>,
    ch: &'static TxChannel,
) -> ! {
    let mut dec: Decoder<{ cobs::decoder_capacity(MAX_MESSAGE) }> = Decoder::new(MAX_MESSAGE);
    let mut out = ChannelOutbox::new(ch);
    let mut pkt = [0u8; PACKET];
    let mut frame_errors: u32 = 0;
    let mut touch = TouchDetector::new();
    let mut prep = motion::Prep::new();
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
                                // Room for the reply first (`outbox`: replies
                                // are never dropped). The frame stays in the
                                // decoder meanwhile; no await below. The wait
                                // races the session's end: a port close or
                                // disconnect drops this request and the rest
                                // of the packet and stops the old session.
                                // And only once M and H answered what L
                                // forwarded before (`LinkCtx::ready`:
                                // replies in request order, ksk-gati): at
                                // most a motion tick while TX has room.
                                // Arrival time, before any wait: the
                                // request's `now` (a relayed group stop
                                // or keepalive is stamped when it came,
                                // not when the wait ended; review ctx3b
                                // major 1).
                                let arrived = crate::hal::TickTimer::now_raw();
                                let mut ended = false;
                                loop {
                                    if !room_or_session_end(&rx, &ctl, ch, &mut touch).await {
                                        ended = true;
                                        break;
                                    }
                                    if motion::link_ready(crate::sites::Site::UsbHandle)
                                        && !ch.is_full()
                                    {
                                        break;
                                    }
                                    embassy_futures::yield_now().await;
                                }
                                if ended {
                                    new_session(&mut dec, ch);
                                    break;
                                }
                                // Segment arithmetic before the lock (ksk-t9n3).
                                let t0 = crate::hal::TickTimer::now_raw();
                                let work = prep.work(msg);
                                let t1 = crate::hal::TickTimer::now_raw();
                                let held =
                                    motion::with_link_at(crate::sites::Site::UsbHandle, |l| {
                                        let h0 = crate::hal::TickTimer::now_raw();
                                        l.ctx.handle_prepared(
                                            &mut l.hal, msg, arrived, work, &mut prep, &mut out,
                                        );
                                        crate::hal::TickTimer::now_raw().wrapping_sub(h0)
                                    });
                                if work.is_some() {
                                    crate::sites::note_segment(
                                        held.unwrap_or(0),
                                        t1.wrapping_sub(t0),
                                    );
                                }
                            }
                            Some(Err(e)) => {
                                frame_errors = frame_errors.wrapping_add(1);
                                // Thread mode is the only writer (no RMW on the M0+).
                                let n = crate::sites::RX_DROPPED.load(Ordering::Relaxed);
                                crate::sites::RX_DROPPED
                                    .store(n.wrapping_add(1), Ordering::Relaxed);
                                warn!("dropped frame: {} ({} so far)", &e, frame_errors);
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
                    if line_changed(&rx, &ctl, &mut touch) {
                        new_session(&mut dec, ch);
                    }
                }
            }
        }
    }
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
