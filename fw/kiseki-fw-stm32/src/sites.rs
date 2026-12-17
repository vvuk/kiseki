// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Lateness attribution for the motion interrupt (ksk-2v2n).
//!
//! SysTick enters late when thread mode masks interrupts (a critical
//! section: the TX channel, embassy internals, the logger's few
//! instructions; since ksk-dhie step 3 no longer the device lock, which
//! became the thread-mode link lock) or an interrupt of equal priority
//! runs. Hardware measured an
//! entry up to 2.3 ms late with the cause unknown. To find it on hardware:
//!
//! * thread-mode code marks the **site** it is in ([`enter`]/[`leave`],
//!   used by `motion::with_link_at` and around the supervisor's log
//!   lines) in [`SITE`] (plain load/store: thread mode is the only writer;
//!   the M0+ has no atomic swap);
//! * the motion interrupt reads [`current`] at entry and records the site
//!   of its worst lateness (`BoardHal::note_tick_entry`): the site that
//!   was marked while the interrupt was held off;
//! * every `with_link_at` records its hold of the link lock (TIM2 inside
//!   it) as that site's longest ([`take_holds`]): how long thread mode's
//!   work per site takes; it no longer holds the motion interrupt off.
//!
//! [`Site::Unmarked`] means no site was marked: the executor between
//! tasks, an interrupt handler (USB, embassy's time driver), a log line
//! outside the marked ones, embassy internals.

use core::cell::Cell;
use core::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;

/// Thread-mode sites (some exist only in builds with that task).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
#[allow(dead_code)]
pub enum Site {
    /// Nothing marked.
    Unmarked = 0,
    /// `LinkCtx::handle` from the USB or UART receive task (the stream
    /// links; the name is kept for the statistics). Under the link lock: header
    /// split, body decode, the request's action, reply encode and queueing
    /// (all fw-core state; decoding outside would need a fw-core API
    /// change, bean ksk-dhie); session start: cancel jobs, host lost.
    UsbHandle,
    /// `LinkCtx::handle` and node traffic from the CAN receive task.
    CanHandle,
    /// Driver register jobs (the one driver task, `drivers.rs`, every
    /// transport). Under the lock: take the job (a copy) and finish it
    /// (reply encode); the transfer and its log line are outside.
    DriverBus,
    /// Socket line jobs: no longer marked since the one driver task (driver
    /// table slice 2) marks `DriverBus` for every transport; the number is
    /// kept (the statistics' site order).
    SocketBus,
    /// EddyProbe sampling and configuration task. Under the lock: store one
    /// sample (`eddy_probe_sample`), take a job or copy the configuration,
    /// finish a job; I2C transfers, the read tick and log lines are outside.
    EddyProbe,
    /// Supervisor: LED, statistics. Under the lock: read fault/host/reboot
    /// state and set the LED pin; take the statistics (copies); the
    /// motion-stall latch. Every log line is after the lock.
    Supervisor,
    /// The supervisor's defmt log lines (with defmt-rtt a whole line was one
    /// critical section; `logger.rs` masks only a few instructions).
    Log,
    /// The link work task (`motion::link_work`): serialising what
    /// housekeeping handed the link (thermal reports, Credits, sensor
    /// batches) into the transmit channel.
    LinkWork,
    /// Any other `motion::with_link`.
    Other,
}

/// Number of sites.
pub const SITES: usize = 10;

/// Names for the log, by `Site as usize`.
#[cfg_attr(not(log), allow(dead_code))] // read by the statistics line only
pub const NAMES: [&str; SITES] = [
    "unmarked",
    "usb-handle",
    "can-handle",
    "driver-bus",
    "socket-bus",
    "eddy-probe",
    "supervisor",
    "log",
    "link-work",
    "other",
];

/// Received frames dropped by the link's framing since boot (USB: COBS or
/// CRC errors, a frame over the size limit), wrapping. A dropped segment
/// request shows up at the device as the next one's `SequenceGap`.
pub static RX_DROPPED: AtomicU32 = AtomicU32::new(0);

/// Partial received frames discarded by a new link session (USB line-state
/// change) since boot (wrapping; bench statistics). Unused by a CAN image
/// without the bench statistics.
#[cfg_attr(link_can, allow(dead_code))]
pub static RX_RESET: AtomicU32 = AtomicU32::new(0);

/// The site thread mode is in now.
pub static SITE: AtomicU8 = AtomicU8::new(0);

/// Longest device-lock hold per site since the last take (device ticks).
static HOLDS: Mutex<ThreadModeRawMutex, Cell<[u32; SITES]>> = Mutex::new(Cell::new([0; SITES]));

/// Mark `site`; returns the previous mark for [`leave`].
pub fn enter(site: Site) -> u8 {
    let prev = SITE.load(Ordering::Relaxed);
    SITE.store(site as u8, Ordering::Relaxed);
    prev
}

/// Restore the mark `prev` and record a lock hold of `held` device ticks
/// for `site` (0: none).
/// Not inlined: thread mode only, called from every lock site (size, ksk-184d).
#[inline(never)]
pub fn leave(prev: u8, site: Site, held: u32) {
    if held > 0 {
        HOLDS.lock(|h| {
            let mut a = h.get();
            if let Some(x) = a.get_mut(site as usize) {
                *x = (*x).max(held);
            }
            h.set(a);
        });
    }
    SITE.store(prev, Ordering::Relaxed);
}

/// The site marked now (motion interrupt, at entry).
pub fn current() -> u8 {
    SITE.load(Ordering::Relaxed)
}

/// Name of site number `s`.
#[cfg_attr(not(log), allow(dead_code))] // read by the statistics line only
pub fn name(s: u8) -> &'static str {
    NAMES.get(usize::from(s)).copied().unwrap_or("?")
}

/// Take (and reset) the longest hold per site.
#[cfg_attr(not(log), allow(dead_code))] // read by the statistics line only
pub fn take_holds() -> [u32; SITES] {
    HOLDS.lock(|h| h.replace([0; SITES]))
}

/// Segment requests handed over with their work done before the lock
/// (`LinkCtx::handle_prepared`, ksk-t9n3): longest link-lock hold of such
/// a request and longest computation of its work (outside the lock), in
/// device ticks, since the last take. Logged with the statistics line
/// (the wire's per-site holds are unchanged: during a bench stream nearly
/// every `usb-handle`/`can-handle` hold is one of these).
static SEGMENT: Mutex<ThreadModeRawMutex, Cell<[u32; 2]>> = Mutex::new(Cell::new([0; 2]));

/// Record one segment request: lock hold `held`, work outside `work`.
#[inline(never)]
pub fn note_segment(held: u32, work: u32) {
    SEGMENT.lock(|c| {
        let [h, w] = c.get();
        c.set([h.max(held), w.max(work)]);
    });
}

/// Take (and reset) [`note_segment`]'s maxima: (hold, work).
#[cfg_attr(not(log), allow(dead_code))] // read by the statistics line only
pub fn take_segment() -> (u32, u32) {
    let [h, w] = SEGMENT.lock(|c| c.replace([0; 2]));
    (h, w)
}
