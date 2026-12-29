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
/// request shows up as the next one's `SequenceGap`; the host sends it again.
pub static RX_DROPPED: AtomicU32 = AtomicU32::new(0);

/// Partial received frames discarded by a new link session (USB line-state
/// change) since boot (wrapping; bench statistics). Unused by a CAN image
/// without the bench statistics.
#[cfg_attr(link_can, allow(dead_code))]
pub static RX_RESET: AtomicU32 = AtomicU32::new(0);

/// UART line errors since boot by kind (`kiseki/link/stats`), wrapping:
/// overrun, framing, noise, parity. 0 on the other links.
#[cfg_attr(not(link_uart), allow(dead_code))]
pub static LINE_ERRORS: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
/// UART receive ring overruns and receive stream restarts, or a CAN
/// controller's receive FIFO overruns, since boot (wrapping).
#[cfg_attr(not(any(link_uart, link_can)), allow(dead_code))]
pub static RX_OVERRUNS: AtomicU32 = AtomicU32::new(0);
/// UART: the longest the receive task went without reading the ring
/// since the last `kiseki/link/stats` (device ticks), a quiet line not
/// counted: a sleep on an empty ring counts only past its 1 ms backstop.
#[cfg_attr(not(link_uart), allow(dead_code))]
pub static RX_GAP_MAX: AtomicU32 = AtomicU32::new(0);

/// Where the UART receive task waits: one of the `RX_AT_*` values, the
/// key of the frame it waits with ([`NO_KEY`]: none) and the tick the
/// wait began. Thread mode writes them; the keepalive-lost warning (motion
/// interrupt) reads them, so a loss names what the task was doing. The
/// three are separate words: a reader that preempts a change can pair one
/// wait's place with the other's key or start, which only a log line
/// shows.
#[cfg_attr(not(link_uart), allow(dead_code))]
pub static RX_AT: AtomicU32 = AtomicU32::new(RX_AT_RUNNING);
/// The key of the frame the receive task waits with ([`RX_AT`]).
#[cfg_attr(not(link_uart), allow(dead_code))]
pub static RX_AT_KEY: AtomicU32 = AtomicU32::new(NO_KEY);
/// The tick the receive task's wait began ([`RX_AT`]).
#[cfg_attr(not(link_uart), allow(dead_code))]
pub static RX_AT_START: AtomicU32 = AtomicU32::new(0);
/// The longest completed wait since boot: ticks, site, key.
#[cfg_attr(not(link_uart), allow(dead_code))]
pub static RX_STALL_MAX: [AtomicU32; 3] =
    [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(NO_KEY)];

/// Not in a wait.
pub const RX_AT_RUNNING: u32 = 0;
/// The ring was empty: waiting for the line to wake it, or the 1 ms
/// backstop timer (`uart_link::POLL`).
pub const RX_AT_LINE: u32 = 1;
/// A frame waits for a free transmit slot (`outbox::wait_room`).
pub const RX_AT_ROOM: u32 = 2;
/// A frame waits for L: M and H to take what L forwarded and their
/// replies to be pumped (`motion::link_ready`), or TX full after the pump.
pub const RX_AT_READY: u32 = 3;
/// `prep.work`: a segment's precomputation (synchronous).
pub const RX_AT_PREP: u32 = 4;
/// `handle_prepared` under the link lock (synchronous).
pub const RX_AT_HANDLE: u32 = 5;
/// No frame (the wait on an empty ring).
pub const NO_KEY: u32 = 0x100;

/// A wait over this is logged when it ends (5 ms).
#[cfg_attr(not(link_uart), allow(dead_code))]
const RX_STALL_LOG: u32 = crate::hal::TICK_HZ / 200;

/// Name of an `RX_AT_*` value.
#[cfg_attr(not(link_uart), allow(dead_code))]
pub fn rx_at_name(at: u32) -> &'static str {
    match at {
        RX_AT_RUNNING => "running",
        RX_AT_LINE => "the line or the 1 ms timer (ring empty)",
        RX_AT_ROOM => "transmit slot",
        RX_AT_READY => "link core ready (M/H intake, replies pumped)",
        RX_AT_PREP => "segment prep",
        RX_AT_HANDLE => "handle",
        _ => "?",
    }
}

/// The receive task enters wait `at` for the frame with `key` (thread
/// mode only).
#[cfg_attr(not(link_uart), allow(dead_code))]
pub fn rx_wait(at: u32, key: u32) -> u32 {
    let now = crate::hal::TickTimer::now_raw();
    RX_AT_START.store(now, Ordering::Relaxed);
    RX_AT_KEY.store(key, Ordering::Relaxed);
    RX_AT.store(at, Ordering::Release);
    now
}

/// Change the site of the wait in progress (its start stays).
#[cfg_attr(not(link_uart), allow(dead_code))]
pub fn rx_wait_site(at: u32) {
    RX_AT.store(at, Ordering::Release);
}

/// The wait that began at `start` ended: kept if the longest, logged if
/// over 5 ms (`room`: ticks of it spent waiting for a transmit slot).
#[cfg_attr(not(link_uart), allow(dead_code))]
pub fn rx_wait_end(start: u32, room: u32) {
    let at = RX_AT.load(Ordering::Relaxed);
    let key = RX_AT_KEY.load(Ordering::Relaxed);
    RX_AT.store(RX_AT_RUNNING, Ordering::Release);
    let d = crate::hal::TickTimer::now_raw().wrapping_sub(start);
    let [max, site, k] = &RX_STALL_MAX;
    if d > max.load(Ordering::Relaxed) {
        site.store(at, Ordering::Relaxed);
        k.store(key, Ordering::Relaxed);
        max.store(d, Ordering::Relaxed);
    }
    if d > RX_STALL_LOG {
        defmt::warn!(
            "UART receive task stalled {} ticks from tick {}: {=str}, frame key {=u32:#x} (0x100: none), {} ticks of it for a transmit slot",
            d,
            start,
            rx_at_name(at),
            key,
            room
        );
    }
}

/// The board's part of `kiseki/link/stats` (fw-core adds its own); takes
/// the receive gap's maximum when `take` (the request does, the
/// keepalive-lost log line does not).
pub fn link_counters(take: bool) -> kiseki_proto::LinkStats {
    let l = |i: usize| LINE_ERRORS.get(i).map_or(0, |a| a.load(Ordering::Relaxed));
    // Thread mode is the only writer of the maximum, and the request runs
    // in thread mode: the load and store cannot lose an update.
    let gap = RX_GAP_MAX.load(Ordering::Relaxed);
    if take {
        RX_GAP_MAX.store(0, Ordering::Relaxed);
    }
    let rx_overruns = RX_OVERRUNS.load(Ordering::Relaxed);
    // What the monitor has not taken yet (it does every 100 ms): a loss
    // just before the request is in the answer.
    #[cfg(link_can)]
    let rx_overruns = rx_overruns.wrapping_add(crate::can_link::pending_rx_lost());
    kiseki_proto::LinkStats {
        line_overrun: l(0),
        line_framing: l(1),
        line_noise: l(2),
        line_parity: l(3),
        rx_overruns,
        frames_dropped: RX_DROPPED.load(Ordering::Relaxed),
        rx_gap_max: gap,
        ..Default::default()
    }
}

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
