// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! USB CDC-ACM link: the Kiseki stream framing (COBS + CRC-16, one frame
//! per datagram) to and from fw-core's `LinkCtx`, as the STM32 image's
//! `usb_link.rs` (same ids, strings, packet size and session rules).
//!
//! Duplicated rather than shared: the STM32 module is written against
//! embassy-stm32's USB pin types, Katapult's 1200-baud touch and the
//! STM32 lateness sites. What differs here: no bootloader touch (the
//! RP2040 is re-flashed through BOOTSEL; a software entry is OPEN), no
//! site attribution, and a bus suspend ends the session (a pulled cable
//! reads as one: no VBUS sensing; `docs/rp2040.md` "Host loss").

use crate::motion;
use crate::outbox::{ChannelOutbox, TX_MESSAGE, TxChannel};
use core::sync::atomic::{AtomicBool, Ordering};
use defmt::{info, warn};
use embassy_futures::join::join3;
use embassy_futures::select::{Either, select};
use embassy_rp::Peri;
use embassy_rp::peripherals::USB;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_usb::class::cdc_acm::{CdcAcmClass, ControlChanged, Receiver, Sender, State};
use embassy_usb::driver::Driver;
use kiseki_fw_support::usb_session::{SuspendCount, UsbSession};
use kiseki_link::cobs::{self, Decoder};

embassy_rp::bind_interrupts!(struct UsbIrqs {
    USBCTRL_IRQ => embassy_rp::usb::InterruptHandler<USB>;
});

/// USB vendor id: pid.codes (0x1209). PLACEHOLDER, as on the STM32 image:
/// with [`USB_PID`] pid.codes' shared test id, for private testing only
/// (bean blt-pq1s).
const USB_VID: u16 = 0x1209;
/// USB product id: pid.codes test PID 0x0001. PLACEHOLDER.
const USB_PID: u16 = 0x0001;

/// Full-speed bulk packet size.
pub const PACKET: usize = 64;

/// Largest message the device accepts (header + body), reported at
/// Identify as `max_message`; the same as the STM32 image.
pub const MAX_MESSAGE: usize = 512;

/// A host has the port open (DTR up), for the status LED.
static SESSION: AtomicBool = AtomicBool::new(false);

/// Whether a host has the serial port open (DTR up).
pub fn session_open() -> bool {
    SESSION.load(Ordering::Relaxed)
}

/// Bus suspends seen (written by [`SuspendWatch`] only).
static SUSPENDS: SuspendCount = SuspendCount::new();
/// Wakes the receive loop after a suspend.
static SUSPEND_SEEN: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// The USB stack's suspend callback. embassy-rp has no VBUS sensing, so a
/// pulled cable (board powered from VIN) reads as an idle bus, which the
/// controller reports as a suspend after 3 ms: the session ends there,
/// as for a closed port (`docs/rp2040.md` "Host loss"). The callback runs
/// in the USB task; it only counts and wakes the receive loop, which owns
/// the session.
struct SuspendWatch;

impl embassy_usb::Handler for SuspendWatch {
    fn suspended(&mut self, suspended: bool) {
        if suspended {
            SUSPENDS.bump();
            SUSPEND_SEEN.signal(());
        }
    }
}

/// Bring up the USB device and run the link forever. The device id is the
/// serial number (`/dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if00`).
pub async fn run(usb: Peri<'static, USB>, device_id: &kiseki_proto::DeviceId) {
    let driver = embassy_rp::usb::Driver::new(usb, UsbIrqs);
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
    let mut suspend = SuspendWatch;
    let mut builder = embassy_usb::Builder::new(
        driver,
        usb_config,
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    builder.handler(&mut suspend);
    let class = CdcAcmClass::new(&mut builder, &mut state, PACKET as u16);
    let mut usb = builder.build();
    let (tx, rx, ctl) = class.split_with_control();
    join3(
        usb.run(),
        rx_loop(rx, ctl, &motion::TX),
        tx_loop(tx, &motion::TX),
    )
    .await;
}

/// Start a new host session (configured, reset/unplug, DTR change,
/// suspend):
/// forget partial input and the old session's replies, cancel its eddy probe
/// job and run fw-core's host-loss handling (groups disarmed).
fn new_session<const N: usize>(dec: &mut Decoder<N>) {
    dec.reset();
    motion::end_session(|l| {
        l.ctx.cancel_eddy_probe_job();
        l.ctx.host_link_lost(&mut l.hal);
    });
}

/// The line changed or a suspend was reported: true if the host session
/// ended (`usb_session`).
fn session_changed(ctl: &ControlChanged<'_>, session: &mut UsbSession) -> bool {
    let suspends = SUSPENDS.get();
    let ended = session.changed(ctl.dtr(), suspends);
    // Thread mode is the only writer (no read-modify-write on the M0+).
    SESSION.store(session.dtr(), Ordering::Relaxed);
    if ended {
        info!(
            "USB session change: DTR {}, suspends {}",
            session.dtr(),
            suspends
        );
    }
    ended
}

/// A line change or a bus suspend.
async fn line_or_suspend(ctl: &ControlChanged<'_>) {
    select(ctl.control_changed(), SUSPEND_SEEN.wait()).await;
}

/// Wait for a free transmit slot, watching the line and the bus
/// meanwhile. False if the session ended first.
async fn room_or_session_end(
    ctl: &ControlChanged<'_>,
    session: &mut UsbSession,
    ch: &TxChannel,
) -> bool {
    if !ch.is_full() {
        return true;
    }
    loop {
        match select(crate::outbox::wait_room(ch), line_or_suspend(ctl)).await {
            Either::First(r) => return r.is_ok(),
            Either::Second(()) => {
                if session_changed(ctl, session) {
                    return false;
                }
            }
        }
    }
}

/// Receive loop: feeds fw-core's link context.
async fn rx_loop<'d, D: Driver<'d>>(
    mut rx: Receiver<'d, D>,
    ctl: ControlChanged<'d>,
    ch: &'static TxChannel,
) -> ! {
    let mut dec: Decoder<{ cobs::decoder_capacity(MAX_MESSAGE) }> = Decoder::new(MAX_MESSAGE);
    let mut out = ChannelOutbox::new(ch);
    let mut pkt = [0u8; PACKET];
    let mut frame_errors: u32 = 0;
    let mut session = UsbSession::new();
    loop {
        rx.wait_connection().await;
        info!("USB configured");
        session.configured(SUSPENDS.get());
        new_session(&mut dec);
        loop {
            match select(rx.read_packet(&mut pkt), line_or_suspend(&ctl)).await {
                Either::First(Ok(n)) => {
                    for &b in pkt.get(..n).unwrap_or(&[]) {
                        match dec.push(b) {
                            Some(Ok(msg)) => {
                                // Arrival time first: a relayed stop is
                                // stamped when it came.
                                let arrived = crate::hal::TickTimer::now_raw();
                                let mut ended = false;
                                loop {
                                    if !room_or_session_end(&ctl, &mut session, ch).await {
                                        ended = true;
                                        break;
                                    }
                                    if motion::link_ready() && !ch.is_full() {
                                        break;
                                    }
                                    embassy_futures::yield_now().await;
                                }
                                if ended {
                                    new_session(&mut dec);
                                    break;
                                }
                                motion::with_link(|l| {
                                    l.ctx.handle(&mut l.hal, msg, arrived, &mut out);
                                });
                            }
                            Some(Err(e)) => {
                                frame_errors = frame_errors.wrapping_add(1);
                                warn!("dropped frame: {} ({} so far)", &e, frame_errors);
                            }
                            None => {}
                        }
                    }
                }
                Either::First(Err(_)) => {
                    info!("USB disconnected");
                    session.disconnected();
                    SESSION.store(false, Ordering::Relaxed);
                    new_session(&mut dec);
                    break;
                }
                Either::Second(()) => {
                    if session_changed(&ctl, &mut session) {
                        new_session(&mut dec);
                    }
                }
            }
        }
    }
}

/// Transmit loop: frames queued datagrams onto the IN endpoint.
async fn tx_loop<'d, D: Driver<'d>>(mut tx: Sender<'d, D>, ch: &TxChannel) -> ! {
    let mut frame = [0u8; cobs::max_frame_len(TX_MESSAGE)];
    loop {
        tx.wait_connection().await;
        loop {
            let d = crate::outbox::receive(ch).await;
            let session = crate::outbox::session();
            let Ok(n) = cobs::encode(d.bytes(), &mut frame) else {
                continue;
            };
            match select(
                write_frame(&mut tx, frame.get(..n).unwrap_or(&[])),
                crate::outbox::session_ended(session),
            )
            .await
            {
                Either::First(Ok(())) | Either::Second(()) => {}
                Either::First(Err(_)) => {
                    crate::outbox::end_session(ch);
                    break;
                }
            }
        }
    }
}

/// One frame as full packets plus a short (possibly empty) last one.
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
