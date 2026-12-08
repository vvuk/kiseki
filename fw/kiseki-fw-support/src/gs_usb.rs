// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The gs_usb device side of the CAN bridge (`docs/can-bridge-proposal.md`,
//! slice 1; interface facts and their sources in `docs/gs-usb-interface.md`),
//! without USB or CAN hardware: control requests, the host-frame codec, the
//! echo slots, error frames and the receive overflow flag. One channel,
//! classic CAN only.
//!
//! The caller (the bridge firmware) owns the hardware and drives [`GsUsb`]
//! from three places:
//!
//! * **EP0**: vendor requests to an interface go to [`GsUsb::control_out`]
//!   and [`GsUsb::control_in`]. [`OutReply::NotMine`] / [`InReply::NotMine`]
//!   mean "let another handler answer"; `Refused` means STALL. An accepted
//!   MODE carries a [`Command`]: [`Command::Start`] (write the timing to
//!   NBTP with [`BitTiming::nbtp`], leave INIT) or [`Command::Reset`]
//!   (INIT + CCE: pending TX and the TX event FIFO are reset; empty the RX
//!   and TX-event rings; abort the gs_usb IN endpoint and discard what the
//!   OUT endpoint holds, so nothing from before the reset reaches the host
//!   or the bus after it).
//!   If the controller then fails to start (INIT does not clear), call
//!   [`GsUsb::start_failed`] and STALL the request: the channel is stopped
//!   again and the next MODE start works.
//! * **Bulk OUT** (one host frame per transfer): take [`GsUsb::session`]
//!   as the OUT read completes (no await between the two) and pass it with
//!   the packet to [`GsUsb::host_frame`]; a packet read before a MODE reset
//!   is then dropped even if a MODE start came before it was handled.
//!   [`HostOut::Transmit`] goes into the TX FIFO with its `marker` as the
//!   message marker. Read the next OUT packet only when the FIFO has room.
//! * **Bulk IN** and the controller's events: [`GsUsb::tx_done`] for each TX
//!   event (marker, timestamp), [`GsUsb::tx_unsent`] / [`GsUsb::tx_flushed`]
//!   when the controller dropped frames it had accepted,
//!   [`GsUsb::rx_overflow`] when a received frame was lost,
//!   [`GsUsb::bus_status`] on every state poll; then [`GsUsb::next_in`]
//!   yields the next IN transfer (echoes, then error frames, then a
//!   received frame from the caller's ring).
//!
//! **Where each call runs.** [`GsUsb`] is thread-mode state only: the EP0
//! handler, the bulk OUT task and the bulk IN task call it (one blocking
//! mutex, never held across an await); the FDCAN interrupt never does.
//! The interrupt only fills the caller's two rings (received frames with
//! their timestamps; TX events as marker and timestamp) and counts what it
//! loses in atomics. The task that drains them calls [`GsUsb::tx_done`] per
//! TX event, [`GsUsb::rx_overflow`] when the lost-frame count moved, and
//! passes the RX ring's pop to [`GsUsb::next_in`]. A lost TX event has no
//! call: the caller keeps the TX event FIFO and its ring at least
//! [`ECHO_SLOTS`] deep, so with at most that many frames outstanding none
//! can be lost. Not to be interleaved: the session capture and the OUT
//! read (above), and a MODE reset with the emptying of both rings (the
//! reset's hardware steps run in the EP0 handler before it answers).
//!
//! Rules this module guarantees (tests in `gs_usb_tests.rs`):
//!
//! * **Exactly one echo** for every host frame accepted while started with
//!   a free echo id: on transmission ([`GsUsb::tx_done`]), at once when the
//!   frame is refused (bad channel, length, flags, DLC, identifier; counted
//!   in [`Stats::refused`], not sent), or when the controller drops it
//!   ([`GsUsb::tx_unsent`], [`GsUsb::tx_flushed`]). The kernel frees a slot
//!   only on an echo (or interface down) and has no TX timeout, so a lost
//!   echo would hold one of its ten slots until the interface goes down.
//!   MODE reset forgets every slot (the kernel freed them all); nothing
//!   from before it is echoed after it.
//! * **Sessions.** Every MODE start advances a 4-bit session, carried in
//!   the message marker's bits 7:4 (the FDCAN marker is 8 bits and the
//!   echo id needs the other four, so it cannot be wider). A TX event or
//!   OUT packet from an earlier session matches nothing for the next 15
//!   MODE starts; on the 16th the session wraps and it would be taken as
//!   one of the current session. The bound holds because nothing outlives
//!   one reset: [`Command::Reset`] resets the TX event FIFO (INIT + CCE)
//!   and the caller empties its TX-event ring; an OUT packet held across
//!   16 MODE starts would need the OUT task to stay unpolled across 32
//!   control transfers.
//! * **Frame size by the MODE flags**: every frame to the host is 24 bytes
//!   when the MODE start carried `HW_TIMESTAMP`, else 20 ([`GsUsb::frame_len`]).
//!   Kernels before 6.1 never set the flag and post 20-byte buffers; a
//!   longer transfer kills one of them for good.
//! * **Bit timing** inside the advertised limits and inside the FDCAN's
//!   range whatever limits the caller passes ([`validate_timing`]).
//!
//! No `unsafe`; no panics (`clippy::indexing_slicing` and
//! `arithmetic_side_effects` warn crate-wide).

use crate::can_timing::BitTiming;

/// Control request numbers (`bRequest`; `docs/gs-usb-interface.md`).
pub mod request {
    /// OUT, wIndex = interface: host byte order (ignored).
    pub const HOST_FORMAT: u8 = 0;
    /// OUT, per channel: nominal bit timing.
    pub const BITTIMING: u8 = 1;
    /// OUT, per channel: start or reset.
    pub const MODE: u8 = 2;
    /// Bus error reporting (not offered).
    pub const BERR: u8 = 3;
    /// IN, per channel: features and bit-timing limits.
    pub const BT_CONST: u8 = 4;
    /// IN, wIndex = interface: channel count and versions.
    pub const DEVICE_CONFIG: u8 = 5;
    /// IN: the 1 MHz timestamp counter.
    pub const TIMESTAMP: u8 = 6;
    /// Identify (not offered).
    pub const IDENTIFY: u8 = 7;
    /// User id (not offered).
    pub const GET_USER_ID: u8 = 8;
    /// User id (not offered).
    pub const SET_USER_ID: u8 = 9;
    /// FD data bit timing (not offered).
    pub const DATA_BITTIMING: u8 = 10;
    /// Extended limits for FD (not offered).
    pub const BT_CONST_EXT: u8 = 11;
    /// Termination (not offered).
    pub const SET_TERMINATION: u8 = 12;
    /// Termination (not offered).
    pub const GET_TERMINATION: u8 = 13;
    /// IN, per channel: bus state and error counters.
    pub const GET_STATE: u8 = 14;
}

/// Feature bits (BT_CONST `feature`) and the MODE flags that share them.
pub mod feature {
    /// Frames to the host carry a 32-bit microsecond timestamp.
    pub const HW_TIMESTAMP: u32 = 1 << 4;
    /// GET_STATE is answered.
    pub const GET_STATE: u32 = 1 << 13;
}

/// Linux `can_id` bits (the host frame's `can_id` uses this encoding).
pub mod can_id {
    /// Extended (29-bit) identifier.
    pub const EFF: u32 = 1 << 31;
    /// Remote frame.
    pub const RTR: u32 = 1 << 30;
    /// Error frame (device to host only).
    pub const ERR: u32 = 1 << 29;
    /// Standard identifier bits.
    pub const SFF_MASK: u32 = 0x7ff;
    /// Extended identifier bits.
    pub const EFF_MASK: u32 = 0x1fff_ffff;
}

/// Linux error-frame classes (`can_id` with [`can_id::ERR`]) and their data.
pub mod err {
    /// Controller problem, detail in data[1].
    pub const CRTL: u32 = 0x04;
    /// Bus off.
    pub const BUSOFF: u32 = 0x40;
    /// Controller restarted (back to error active).
    pub const RESTARTED: u32 = 0x100;
    /// Error counters in data[6] (TX) and data[7] (RX).
    pub const CNT: u32 = 0x200;
    /// data[1]: RX error warning level reached.
    pub const CRTL_RX_WARNING: u8 = 0x04;
    /// data[1]: TX error warning level reached.
    pub const CRTL_TX_WARNING: u8 = 0x08;
    /// data[1]: RX error passive.
    pub const CRTL_RX_PASSIVE: u8 = 0x10;
    /// data[1]: TX error passive.
    pub const CRTL_TX_PASSIVE: u8 = 0x20;
    /// data[1]: back to error active.
    pub const CRTL_ACTIVE: u8 = 0x40;
    /// Data length of an error frame.
    pub const DLC: u8 = 8;
}

/// Host-frame `flags` bit: frames were lost before this one.
pub const FLAG_OVERFLOW: u8 = 1 << 0;
/// `echo_id` of a received frame (and of an error frame).
pub const ECHO_ID_RX: u32 = 0xffff_ffff;
/// Unechoed frames the kernel keeps per channel (`GS_MAX_TX_URBS`); echo
/// ids are `0..ECHO_SLOTS`.
pub const ECHO_SLOTS: usize = 10;
/// Host frame without timestamp.
pub const FRAME_LEN: usize = 20;
/// Host frame with timestamp.
pub const FRAME_LEN_TS: usize = 24;
/// Error frames waiting for the IN endpoint; the oldest is dropped when a
/// fifth arrives (the kernel's state follows the latest).
pub const ERROR_QUEUE: usize = 4;

/// Bus error warning level (ISO 11898-1): a counter at or above 96.
const WARNING_LEVEL: u8 = 96;
/// Error passive level: a counter at or above 128.
const PASSIVE_LEVEL: u8 = 128;

/// FDCAN nominal bit-timing ranges (RM0468 Rev 3, FDCAN_NBTP, 61.5.7
/// p. 2571): the register fields hold the value minus one, and "The CAN
/// bit time may be programed in the range of 4 to 81 tq". Every timing
/// accepted keeps to these, whatever [`Limits`] advertise.
pub mod hw {
    /// NTSEG1 + 1.
    pub const TSEG1_MAX: u32 = 256;
    /// NTSEG2 + 1.
    pub const TSEG2_MAX: u32 = 128;
    /// NSJW + 1.
    pub const SJW_MAX: u32 = 128;
    /// NBRP + 1.
    pub const BRP_MAX: u32 = 512;
    /// Fewest quanta per bit (sync + TSEG1 + TSEG2).
    pub const QUANTA_MIN: u32 = 4;
    /// Most quanta per bit.
    pub const QUANTA_MAX: u32 = 81;
}

/// The bit-timing limits advertised in BT_CONST. The kernel computes the
/// timing for a requested rate within them and sends it with BITTIMING.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The controller's kernel clock in Hz.
    pub fclk_can: u32,
    /// TSEG1 = prop_seg + phase_seg1, in quanta.
    pub tseg1_min: u32,
    /// See `tseg1_min`.
    pub tseg1_max: u32,
    /// TSEG2 = phase_seg2, in quanta.
    pub tseg2_min: u32,
    /// See `tseg2_min`.
    pub tseg2_max: u32,
    /// Largest resynchronisation jump width.
    pub sjw_max: u32,
    /// Prescaler range and step.
    pub brp_min: u32,
    /// See `brp_min`.
    pub brp_max: u32,
    /// See `brp_min`.
    pub brp_inc: u32,
}

impl Limits {
    /// The limits for an STM32 FDCAN with kernel clock `fclk_can`:
    /// TSEG1 2..=64, TSEG2 1..=16, SJW up to 16, prescaler 1..=512. The
    /// bit is then 4..=81 quanta, the FDCAN's range; the kernel takes a
    /// larger prescaler where a rate would need more quanta (25 MHz:
    /// 125 kbit/s as 5 x 40 tq rather than 1 x 200 tq).
    pub const fn fdcan(fclk_can: u32) -> Self {
        Self {
            fclk_can,
            tseg1_min: 2,
            tseg1_max: 64,
            tseg2_min: 1,
            tseg2_max: 16,
            sjw_max: 16,
            brp_min: 1,
            brp_max: hw::BRP_MAX,
            brp_inc: 1,
        }
    }

    /// Whether every timing these limits allow fits the FDCAN ([`hw`]).
    /// Limits that fail are still safe to use (each timing is checked
    /// against [`hw`] as well), but the kernel could then pick a timing
    /// the device refuses, and `ip link set up` would fail.
    pub const fn fit_hardware(&self) -> bool {
        self.fclk_can != 0
            && self.tseg1_min >= 1
            && self.tseg1_min <= self.tseg1_max
            && self.tseg1_max <= hw::TSEG1_MAX
            && self.tseg2_min >= 1
            && self.tseg2_min <= self.tseg2_max
            && self.tseg2_max <= hw::TSEG2_MAX
            && self.sjw_max >= 1
            && self.sjw_max <= hw::SJW_MAX
            && self.brp_min >= 1
            && self.brp_min <= self.brp_max
            && self.brp_max <= hw::BRP_MAX
            && self.brp_inc >= 1
            && self
                .tseg1_min
                .saturating_add(self.tseg2_min)
                .saturating_add(1)
                >= hw::QUANTA_MIN
            && self
                .tseg1_max
                .saturating_add(self.tseg2_max)
                .saturating_add(1)
                <= hw::QUANTA_MAX
    }
}

/// BITTIMING as the kernel sends it (each a little-endian `u32`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawTiming {
    /// Propagation segment, quanta.
    pub prop_seg: u32,
    /// Phase segment 1, quanta.
    pub phase_seg1: u32,
    /// Phase segment 2, quanta.
    pub phase_seg2: u32,
    /// Resynchronisation jump width, quanta.
    pub sjw: u32,
    /// Prescaler (kernel clock periods per quantum).
    pub brp: u32,
}

/// Why a request was refused (the caller STALLs; the reason is for its
/// log).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Refusal {
    /// Data or wLength does not match the request's structure.
    Length,
    /// wValue names a channel other than 0.
    Channel,
    /// A request not offered, or sent in the wrong direction.
    Unsupported,
    /// BITTIMING outside the limits (or the FDCAN's range).
    Timing,
    /// BITTIMING or MODE start while started.
    Started,
    /// MODE start before any BITTIMING.
    NoTiming,
    /// MODE start during the boot-check lockout.
    Lockout,
    /// MODE value other than reset (0) or start (1).
    Mode,
    /// MODE flags not offered.
    Flags,
}

/// What a MODE request asks of the controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Nothing to do on the hardware.
    None,
    /// Apply `timing` (TSEG1 = prop_seg + phase_seg1 already summed; write
    /// [`BitTiming::nbtp`]) and join the bus. Frames to the host are
    /// [`GsUsb::frame_len`] bytes from now on.
    Start(BitTiming),
    /// Leave the bus: INIT and CCE (pending TX and TX events reset), empty
    /// the rings, abort the IN endpoint, discard the OUT endpoint's data.
    Reset,
}

/// The answer to a control OUT request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutReply {
    /// Not addressed to this interface: another handler may take it.
    NotMine,
    /// STALL.
    Refused(Refusal),
    /// Accept (zero-length status).
    Accepted(Command),
}

/// The answer to a control IN request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InReply {
    /// Not addressed to this interface.
    NotMine,
    /// STALL.
    Refused(Refusal),
    /// The first `n` bytes of the buffer are the answer.
    Data(usize),
}

/// The fields of a vendor request to an interface that matter here (the
/// caller has checked type = vendor and recipient = interface).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Control {
    /// bRequest.
    pub request: u8,
    /// wValue: the channel for per-channel requests.
    pub value: u16,
    /// wIndex: the interface for HOST_FORMAT and DEVICE_CONFIG, 0 for the
    /// rest.
    pub index: u16,
    /// wLength.
    pub length: u16,
}

/// A classic CAN frame, identifier in the Linux `can_id` encoding
/// ([`can_id`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CanFrame {
    /// Identifier and flags.
    pub can_id: u32,
    /// Data length code, 0..=8.
    pub dlc: u8,
    /// Data; bytes past `dlc` are zero on frames built here.
    pub data: [u8; 8],
}

impl CanFrame {
    /// A data or remote frame (`id` masked to 11 or 29 bits, `data`
    /// truncated to 8 bytes).
    pub fn new(id: u32, extended: bool, remote: bool, data: &[u8]) -> Self {
        let mut f = Self {
            can_id: if extended {
                (id & can_id::EFF_MASK) | can_id::EFF
            } else {
                id & can_id::SFF_MASK
            },
            dlc: 0,
            data: [0; 8],
        };
        if remote {
            f.can_id |= can_id::RTR;
        }
        for (d, s) in f.data.iter_mut().zip(data) {
            *d = *s;
            f.dlc = f.dlc.saturating_add(1);
        }
        f
    }

    /// The 11- or 29-bit identifier.
    pub const fn id(&self) -> u32 {
        if self.extended() {
            self.can_id & can_id::EFF_MASK
        } else {
            self.can_id & can_id::SFF_MASK
        }
    }

    /// Extended identifier.
    pub const fn extended(&self) -> bool {
        self.can_id & can_id::EFF != 0
    }

    /// Remote frame.
    pub const fn remote(&self) -> bool {
        self.can_id & can_id::RTR != 0
    }
}

/// `gs_host_frame`, classic CAN: 20 bytes, then the timestamp (24).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HostFrame {
    /// Echo id of a host frame, or [`ECHO_ID_RX`].
    pub echo_id: u32,
    /// The frame.
    pub frame: CanFrame,
    /// Channel (0).
    pub channel: u8,
    /// [`FLAG_OVERFLOW`]; FD bits are refused.
    pub flags: u8,
    /// Microseconds (TIM3 on the H723), sent with [`FRAME_LEN_TS`] only.
    pub timestamp_us: u32,
}

impl HostFrame {
    /// Decodes at least [`FRAME_LEN`] bytes (a timestamp is read when 24
    /// are present). `None` when shorter.
    pub fn decode(b: &[u8]) -> Option<Self> {
        let head = b.get(..FRAME_LEN)?;
        let mut data = [0u8; 8];
        data.copy_from_slice(head.get(12..20)?);
        Some(Self {
            echo_id: le32(head, 0)?,
            frame: CanFrame {
                can_id: le32(head, 4)?,
                dlc: *head.get(8)?,
                data,
            },
            channel: *head.get(9)?,
            flags: *head.get(10)?,
            timestamp_us: le32(b, 20).unwrap_or(0),
        })
    }

    /// Writes the frame into `out`: [`FRAME_LEN_TS`] bytes with the
    /// timestamp, else [`FRAME_LEN`]. `None` if `out` is too short.
    pub fn encode(&self, out: &mut [u8], timestamp: bool) -> Option<usize> {
        let n = if timestamp { FRAME_LEN_TS } else { FRAME_LEN };
        let o = out.get_mut(..n)?;
        put32(o, 0, self.echo_id)?;
        put32(o, 4, self.frame.can_id)?;
        *o.get_mut(8)? = self.frame.dlc;
        *o.get_mut(9)? = self.channel;
        *o.get_mut(10)? = self.flags;
        *o.get_mut(11)? = 0;
        o.get_mut(12..20)?.copy_from_slice(&self.frame.data);
        if timestamp {
            put32(o, 20, self.timestamp_us)?;
        }
        Some(n)
    }
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([
        *s.first()?,
        *s.get(1)?,
        *s.get(2)?,
        *s.get(3)?,
    ]))
}

fn put32(b: &mut [u8], at: usize, v: u32) -> Option<()> {
    b.get_mut(at..at.checked_add(4)?)?
        .copy_from_slice(&v.to_le_bytes());
    Some(())
}

/// Checks a BITTIMING against `limits` and the FDCAN's ranges ([`hw`]):
/// TSEG1 = prop_seg + phase_seg1 and TSEG2 = phase_seg2 within both, SJW
/// 1..=`sjw_max` and no larger than TSEG2 (RM0468: NSJW "should be smaller
/// than NTSEG2" in programmed values; the node link's own timings use
/// SJW = TSEG2), the prescaler on the advertised grid, 4..=81 quanta.
/// The result is in quanta, ready for [`BitTiming::nbtp`].
pub fn validate_timing(t: &RawTiming, limits: &Limits) -> Option<BitTiming> {
    let tseg1 = t.prop_seg.checked_add(t.phase_seg1)?;
    let tseg2 = t.phase_seg2;
    let in_range = |v: u32, lo: u32, hi: u32, hw_max: u32| v >= lo.max(1) && v <= hi.min(hw_max);
    let quanta = tseg1.checked_add(tseg2)?.checked_add(1)?;
    let ok = in_range(tseg1, limits.tseg1_min, limits.tseg1_max, hw::TSEG1_MAX)
        && in_range(tseg2, limits.tseg2_min, limits.tseg2_max, hw::TSEG2_MAX)
        && in_range(t.sjw, 1, limits.sjw_max, hw::SJW_MAX)
        && t.sjw <= tseg2
        && in_range(t.brp, limits.brp_min, limits.brp_max, hw::BRP_MAX)
        && limits.brp_inc >= 1
        && t.brp
            .checked_sub(limits.brp_min)?
            .checked_rem(limits.brp_inc)?
            == 0
        && (hw::QUANTA_MIN..=hw::QUANTA_MAX).contains(&quanta);
    if !ok {
        return None;
    }
    // Every value is at most 512 here.
    Some(BitTiming {
        prescaler: u16::try_from(t.brp).ok()?,
        seg1: u16::try_from(tseg1).ok()?,
        seg2: u16::try_from(tseg2).ok()?,
        sjw: u16::try_from(t.sjw).ok()?,
    })
}

/// What the device offers and says about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    /// The gs_usb interface number (HOST_FORMAT and DEVICE_CONFIG carry it
    /// in wIndex; 0 on the bridge).
    pub interface: u8,
    /// DEVICE_CONFIG `sw_version`.
    pub sw_version: u32,
    /// DEVICE_CONFIG `hw_version`.
    pub hw_version: u32,
    /// BT_CONST.
    pub limits: Limits,
    /// Offer [`feature::HW_TIMESTAMP`] and answer TIMESTAMP.
    pub hw_timestamp: bool,
    /// Offer [`feature::GET_STATE`] and answer GET_STATE.
    pub get_state: bool,
}

/// Bus error state (ISO 11898-1 fault confinement).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum BusState {
    /// Error active, both counters below 96.
    #[default]
    Active,
    /// A counter at 96 or above.
    Warning,
    /// A counter at 128 or above.
    Passive,
    /// Bus off.
    BusOff,
}

/// The controller's state and error counters, read by the caller
/// (FDCAN_PSR, FDCAN_ECR).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BusStatus {
    /// The state.
    pub state: BusState,
    /// Receive error counter (128 when the controller says receive error
    /// passive).
    pub rx_err: u8,
    /// Transmit error counter.
    pub tx_err: u8,
}

/// What became of a host frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOut {
    /// Put `frame` into the TX FIFO with message marker `marker`; report
    /// its TX event with [`GsUsb::tx_done`].
    Transmit {
        /// The frame.
        frame: CanFrame,
        /// Message marker (generation in bits 7:4, echo id in 3:0).
        marker: u8,
    },
    /// Refused: its echo is queued (not sent on the bus).
    Echoed,
    /// Dropped without an echo: not started, read in an earlier session,
    /// too short to name an echo id, an echo id the kernel never uses, or
    /// an id still in flight.
    Dropped(DropReason),
}

/// Why a host frame got no echo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum DropReason {
    /// Not started (the kernel freed every slot at MODE reset).
    Stopped,
    /// Read in an earlier session (before a MODE reset that a MODE start
    /// has since followed): the kernel freed its slot at the reset.
    OldSession,
    /// Fewer than 4 bytes.
    Short,
    /// Echo id 10 or above.
    EchoId,
    /// The echo id is still in flight here: a kernel that reuses an id
    /// before its echo; echoing again would answer one frame twice.
    SlotBusy,
}

/// Counters for the device log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stats {
    /// Host frames queued for transmission.
    pub tx_queued: u32,
    /// Host frames echoed after transmission.
    pub tx_sent: u32,
    /// Host frames refused (echoed, not sent).
    pub refused: u32,
    /// Host frames the controller dropped (echoed, not sent).
    pub unsent: u32,
    /// Host frames dropped without an echo.
    pub dropped: u32,
    /// TX events that matched no frame in flight.
    pub stale_events: u32,
    /// Received frames delivered.
    pub rx: u32,
    /// Receive overflows reported by the caller.
    pub rx_overflows: u32,
    /// Error frames delivered.
    pub error_frames: u32,
    /// Error frames dropped from a full queue.
    pub error_frames_lost: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    Free,
    /// In the TX FIFO, waiting for its TX event.
    Queued(HostFrame),
    /// Waiting for the IN endpoint.
    Echo(HostFrame),
}

/// FIFO of small values (echo ids in completion order, error frames).
#[derive(Debug, Clone, Copy)]
struct Queue<T: Copy, const N: usize> {
    items: [T; N],
    head: usize,
    len: usize,
}

impl<T: Copy, const N: usize> Queue<T, N> {
    const fn new(fill: T) -> Self {
        Self {
            items: [fill; N],
            head: 0,
            len: 0,
        }
    }

    /// Appends; when full, the oldest is dropped (returns `false`).
    fn push(&mut self, v: T) -> bool {
        let kept = self.len < N;
        if !kept {
            self.pop();
        }
        let at = self.head.wrapping_add(self.len).checked_rem(N).unwrap_or(0);
        if let Some(s) = self.items.get_mut(at) {
            *s = v;
            self.len = self.len.saturating_add(1);
        }
        kept
    }

    fn pop(&mut self) -> Option<T> {
        if self.len == 0 {
            return None;
        }
        let v = *self.items.get(self.head)?;
        self.head = self.head.wrapping_add(1).checked_rem(N).unwrap_or(0);
        self.len = self.len.saturating_sub(1);
        Some(v)
    }

    fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
    }
}

/// The gs_usb device state for one channel. See the module docs for how
/// the caller drives it.
#[derive(Debug, Clone)]
pub struct GsUsb {
    cfg: Config,
    timing: Option<BitTiming>,
    started: bool,
    timestamps: bool,
    lockout: bool,
    /// Bits 7:4 of every message marker; advanced at each MODE start.
    generation: u8,
    slots: [Slot; ECHO_SLOTS],
    echo_order: Queue<u8, ECHO_SLOTS>,
    errors: Queue<CanFrame, ERROR_QUEUE>,
    overflow: bool,
    bus: BusStatus,
    reported: BusState,
    stats: Stats,
}

impl GsUsb {
    /// Stopped, no bit timing, no lockout.
    pub const fn new(cfg: Config) -> Self {
        Self {
            cfg,
            timing: None,
            started: false,
            timestamps: false,
            lockout: false,
            generation: 0,
            slots: [Slot::Free; ECHO_SLOTS],
            echo_order: Queue::new(0),
            errors: Queue::new(CanFrame {
                can_id: 0,
                dlc: 0,
                data: [0; 8],
            }),
            overflow: false,
            bus: BusStatus {
                state: BusState::Active,
                rx_err: 0,
                tx_err: 0,
            },
            reported: BusState::Active,
            stats: Stats {
                tx_queued: 0,
                tx_sent: 0,
                refused: 0,
                unsent: 0,
                dropped: 0,
                stale_events: 0,
                rx: 0,
                rx_overflows: 0,
                error_frames: 0,
                error_frames_lost: 0,
            },
        }
    }

    /// The configuration.
    pub const fn config(&self) -> &Config {
        &self.cfg
    }

    /// MODE start accepted and no reset since.
    pub const fn is_started(&self) -> bool {
        self.started
    }

    /// The bit timing from the last accepted BITTIMING.
    pub const fn timing(&self) -> Option<BitTiming> {
        self.timing
    }

    /// Bytes per frame to the host: [`FRAME_LEN_TS`] when the last MODE
    /// start set `HW_TIMESTAMP`, else [`FRAME_LEN`].
    pub const fn frame_len(&self) -> usize {
        if self.timestamps {
            FRAME_LEN_TS
        } else {
            FRAME_LEN
        }
    }

    /// The session (advanced at every MODE start, 4 bits, the upper half
    /// of every message marker; it wraps after 16 starts, see the module
    /// docs). The bulk OUT task takes it as each OUT read completes and
    /// passes it to [`GsUsb::host_frame`]. A caller that holds a frame from
    /// [`GsUsb::next_in`] across an await before arming the IN endpoint
    /// checks [`GsUsb::is_session`] first and drops the frame if a MODE
    /// reset came in between (the fallback when the USB driver cannot
    /// abort an armed IN transfer).
    pub const fn session(&self) -> u8 {
        self.generation
    }

    /// Started, and still the session `s` came from.
    pub const fn is_session(&self, s: u8) -> bool {
        self.started && s == self.generation
    }

    /// The counters.
    pub const fn stats(&self) -> &Stats {
        &self.stats
    }

    /// Echo ids in use (queued for transmission or waiting to be echoed).
    pub fn in_flight(&self) -> usize {
        self.slots.iter().filter(|s| **s != Slot::Free).count()
    }

    /// Frames handed to the TX FIFO and not yet reported sent or dropped.
    pub fn queued(&self) -> usize {
        self.slots
            .iter()
            .filter(|s| matches!(s, Slot::Queued(_)))
            .count()
    }

    /// Boot-check lockout: MODE start is refused while set (the FDCAN
    /// clock is the crystal). Does not stop a running channel.
    pub fn set_lockout(&mut self, on: bool) {
        self.lockout = on;
    }

    /// A control OUT request with its data stage.
    pub fn control_out(&mut self, ctl: Control, data: &[u8]) -> OutReply {
        if !self.addressed(ctl) {
            return OutReply::NotMine;
        }
        match self.out_request(ctl, data) {
            Ok(c) => OutReply::Accepted(c),
            Err(r) => OutReply::Refused(r),
        }
    }

    /// A control IN request; the answer goes into `buf`. `now_us` is the
    /// timestamp counter (for TIMESTAMP).
    pub fn control_in(&mut self, ctl: Control, buf: &mut [u8], now_us: u32) -> InReply {
        if !self.addressed(ctl) {
            return InReply::NotMine;
        }
        match self.in_request(ctl, buf, now_us) {
            Ok(n) => InReply::Data(n),
            Err(r) => InReply::Refused(r),
        }
    }

    /// HOST_FORMAT and DEVICE_CONFIG name the interface in wIndex; every
    /// per-channel request carries wIndex 0.
    fn addressed(&self, ctl: Control) -> bool {
        match ctl.request {
            request::HOST_FORMAT | request::DEVICE_CONFIG => {
                ctl.index == u16::from(self.cfg.interface)
            }
            _ => ctl.index == 0,
        }
    }

    fn out_request(&mut self, ctl: Control, data: &[u8]) -> Result<Command, Refusal> {
        match ctl.request {
            request::HOST_FORMAT => {
                // Little-endian like the kernel's 0x0000beef; the value is
                // not checked (candleLight ignores it too).
                expect_len(data, 4)?;
                Ok(Command::None)
            }
            request::BITTIMING => {
                channel(ctl)?;
                expect_len(data, 20)?;
                if self.started {
                    return Err(Refusal::Started);
                }
                let raw = RawTiming {
                    prop_seg: word(data, 0)?,
                    phase_seg1: word(data, 1)?,
                    phase_seg2: word(data, 2)?,
                    sjw: word(data, 3)?,
                    brp: word(data, 4)?,
                };
                let t = validate_timing(&raw, &self.cfg.limits).ok_or(Refusal::Timing)?;
                self.timing = Some(t);
                Ok(Command::None)
            }
            request::MODE => {
                channel(ctl)?;
                expect_len(data, 8)?;
                match word(data, 0)? {
                    0 => {
                        self.reset();
                        Ok(Command::Reset)
                    }
                    1 => self.start(word(data, 1)?),
                    _ => Err(Refusal::Mode),
                }
            }
            _ => Err(Refusal::Unsupported),
        }
    }

    fn in_request(&mut self, ctl: Control, buf: &mut [u8], now_us: u32) -> Result<usize, Refusal> {
        match ctl.request {
            request::DEVICE_CONFIG => {
                // reserved[3], icount = channels - 1, sw, hw.
                answer(ctl, buf, &[0, self.cfg.sw_version, self.cfg.hw_version])
            }
            request::BT_CONST => {
                channel(ctl)?;
                let l = &self.cfg.limits;
                answer(
                    ctl,
                    buf,
                    &[
                        self.features(),
                        l.fclk_can,
                        l.tseg1_min,
                        l.tseg1_max,
                        l.tseg2_min,
                        l.tseg2_max,
                        l.sjw_max,
                        l.brp_min,
                        l.brp_max,
                        l.brp_inc,
                    ],
                )
            }
            request::TIMESTAMP if self.cfg.hw_timestamp => answer(ctl, buf, &[now_us]),
            request::GET_STATE if self.cfg.get_state => {
                channel(ctl)?;
                let state = if self.started {
                    self.bus.state as u32
                } else {
                    4 // GS_CAN_STATE_STOPPED
                };
                answer(
                    ctl,
                    buf,
                    &[
                        state,
                        u32::from(self.bus.rx_err),
                        u32::from(self.bus.tx_err),
                    ],
                )
            }
            _ => Err(Refusal::Unsupported),
        }
    }

    fn features(&self) -> u32 {
        let mut f = 0;
        if self.cfg.hw_timestamp {
            f |= feature::HW_TIMESTAMP;
        }
        if self.cfg.get_state {
            f |= feature::GET_STATE;
        }
        f
    }

    fn start(&mut self, flags: u32) -> Result<Command, Refusal> {
        if self.started {
            return Err(Refusal::Started);
        }
        // Only HW_TIMESTAMP is a MODE flag the device offers.
        let offered = if self.cfg.hw_timestamp {
            feature::HW_TIMESTAMP
        } else {
            0
        };
        if flags & !offered != 0 {
            return Err(Refusal::Flags);
        }
        if self.lockout {
            return Err(Refusal::Lockout);
        }
        let timing = self.timing.ok_or(Refusal::NoTiming)?;
        self.forget();
        self.started = true;
        self.timestamps = flags & feature::HW_TIMESTAMP != 0;
        self.generation = self.generation.wrapping_add(1) & 0x0f;
        // The kernel sets the state to error active at open.
        self.bus = BusStatus::default();
        self.reported = BusState::Active;
        Ok(Command::Start(timing))
    }

    fn reset(&mut self) {
        self.started = false;
        self.forget();
    }

    /// The controller did not start after an accepted MODE start (INIT did
    /// not clear): back to stopped, every slot forgotten, nothing echoed.
    /// The caller STALLs the MODE request, so the kernel sees the start
    /// fail; the next MODE start works as usual (the session stays
    /// advanced, so nothing from the failed one matches later). No effect
    /// while stopped.
    pub fn start_failed(&mut self) {
        self.reset();
    }

    /// Drops every slot, echo, error frame and the overflow flag.
    fn forget(&mut self) {
        self.slots = [Slot::Free; ECHO_SLOTS];
        self.echo_order.clear();
        self.errors.clear();
        self.overflow = false;
    }

    /// A bulk OUT transfer (one host frame). `session` is
    /// [`GsUsb::session`] taken when the packet was read: a packet from an
    /// earlier session is dropped ([`DropReason::OldSession`]). `now_us`
    /// stamps the echo of a refused frame.
    pub fn host_frame(&mut self, bytes: &[u8], now_us: u32, session: u8) -> HostOut {
        let out = if self.started && session != self.generation {
            HostOut::Dropped(DropReason::OldSession)
        } else {
            self.host_frame_inner(bytes, now_us)
        };
        match out {
            HostOut::Transmit { .. } => self.stats.tx_queued = self.stats.tx_queued.wrapping_add(1),
            HostOut::Echoed => self.stats.refused = self.stats.refused.wrapping_add(1),
            HostOut::Dropped(_) => self.stats.dropped = self.stats.dropped.wrapping_add(1),
        }
        out
    }

    fn host_frame_inner(&mut self, bytes: &[u8], now_us: u32) -> HostOut {
        if !self.started {
            return HostOut::Dropped(DropReason::Stopped);
        }
        let Some(echo_id) = le32(bytes, 0) else {
            return HostOut::Dropped(DropReason::Short);
        };
        let Some(id) = u8::try_from(echo_id)
            .ok()
            .filter(|i| usize::from(*i) < ECHO_SLOTS)
        else {
            return HostOut::Dropped(DropReason::EchoId);
        };
        let Some(slot) = self.slots.get_mut(usize::from(id)) else {
            return HostOut::Dropped(DropReason::EchoId);
        };
        if *slot != Slot::Free {
            return HostOut::Dropped(DropReason::SlotBusy);
        }
        // The echo copies what arrived (zero-filled when short), on
        // channel 0 whatever the host wrote: the kernel detaches the
        // device on a frame for a channel it does not have.
        let mut padded = [0u8; FRAME_LEN];
        for (d, s) in padded.iter_mut().zip(bytes) {
            *d = *s;
        }
        let mut hf = HostFrame::decode(&padded).unwrap_or_default();
        let sendable = (FRAME_LEN..=FRAME_LEN_TS).contains(&bytes.len())
            && hf.channel == 0
            && hf.flags == 0
            && hf.frame.dlc <= 8
            && hf.frame.can_id & can_id::ERR == 0
            && (hf.frame.extended() || hf.frame.can_id & can_id::EFF_MASK & !can_id::SFF_MASK == 0);
        hf.echo_id = echo_id;
        hf.channel = 0;
        hf.flags = 0;
        hf.timestamp_us = now_us;
        if sendable {
            // Bytes past the DLC are not sent; zero them in the echo too.
            let keep = if hf.frame.remote() {
                0
            } else {
                usize::from(hf.frame.dlc)
            };
            for (i, d) in hf.frame.data.iter_mut().enumerate() {
                if i >= keep {
                    *d = 0;
                }
            }
            *slot = Slot::Queued(hf);
            HostOut::Transmit {
                frame: hf.frame,
                marker: (self.generation << 4) | id,
            }
        } else {
            *slot = Slot::Echo(hf);
            self.echo_order.push(id);
            HostOut::Echoed
        }
    }

    /// A TX event: the frame with message marker `marker` went out on the
    /// bus at `timestamp_us`. `false` (counted) when no frame of this
    /// session waits for it.
    pub fn tx_done(&mut self, marker: u8, timestamp_us: u32) -> bool {
        let ok = self.complete(marker, timestamp_us);
        if ok {
            self.stats.tx_sent = self.stats.tx_sent.wrapping_add(1);
        } else {
            self.stats.stale_events = self.stats.stale_events.wrapping_add(1);
        }
        ok
    }

    /// The frame with `marker` will never be sent (the FIFO write failed,
    /// or the controller dropped it): echo it now.
    pub fn tx_unsent(&mut self, marker: u8, now_us: u32) -> bool {
        let ok = self.complete(marker, now_us);
        if ok {
            self.stats.unsent = self.stats.unsent.wrapping_add(1);
        }
        ok
    }

    /// The controller dropped every pending frame (CCE set while started):
    /// echo all of them now, in echo-id order (the order they entered the
    /// FIFO is not kept; the design never takes this path).
    pub fn tx_flushed(&mut self, now_us: u32) {
        for id in 0..ECHO_SLOTS {
            if let Some(Slot::Queued(_)) = self.slots.get(id) {
                let marker = (self.generation << 4) | (id as u8);
                self.tx_unsent(marker, now_us);
            }
        }
    }

    fn complete(&mut self, marker: u8, timestamp_us: u32) -> bool {
        if !self.started || marker >> 4 != self.generation {
            return false;
        }
        let id = marker & 0x0f;
        let Some(slot) = self.slots.get_mut(usize::from(id)) else {
            return false;
        };
        let Slot::Queued(mut hf) = *slot else {
            return false;
        };
        hf.timestamp_us = timestamp_us;
        *slot = Slot::Echo(hf);
        self.echo_order.push(id);
        true
    }

    /// A received frame was lost (ring full, controller FIFO overrun): the
    /// next frame to the host carries [`FLAG_OVERFLOW`].
    pub fn rx_overflow(&mut self) {
        self.stats.rx_overflows = self.stats.rx_overflows.wrapping_add(1);
        if self.started {
            self.overflow = true;
        }
    }

    /// The controller's state, polled by the caller. While started, a
    /// change of state queues the error frames that tell the kernel
    /// (warning and passive as `CRTL`, bus off, `RESTARTED` on leaving bus
    /// off, `CRTL` active on going back to active).
    pub fn bus_status(&mut self, status: BusStatus) {
        self.bus = status;
        if !self.started || status.state == self.reported {
            return;
        }
        let prev = self.reported;
        self.reported = status.state;
        let frame = |class: u32, crtl: u8| CanFrame {
            can_id: can_id::ERR | err::CNT | class,
            dlc: err::DLC,
            data: [0, crtl, 0, 0, 0, 0, status.tx_err, status.rx_err],
        };
        if status.state == BusState::BusOff {
            self.error_frame(frame(err::BUSOFF, 0));
            return;
        }
        if prev == BusState::BusOff {
            self.error_frame(frame(err::RESTARTED, 0));
        }
        let crtl = match status.state {
            BusState::Warning => direction_bits(
                status,
                WARNING_LEVEL,
                err::CRTL_TX_WARNING,
                err::CRTL_RX_WARNING,
            ),
            BusState::Passive => direction_bits(
                status,
                PASSIVE_LEVEL,
                err::CRTL_TX_PASSIVE,
                err::CRTL_RX_PASSIVE,
            ),
            // From bus off the RESTARTED frame already says active.
            BusState::Active if prev != BusState::BusOff => err::CRTL_ACTIVE,
            _ => return,
        };
        self.error_frame(frame(err::CRTL, crtl));
    }

    fn error_frame(&mut self, f: CanFrame) {
        if !self.errors.push(f) {
            self.stats.error_frames_lost = self.stats.error_frames_lost.wrapping_add(1);
        }
    }

    /// The next frame for the bulk IN endpoint, written into `buf`
    /// ([`GsUsb::frame_len`] bytes, returned): an echo first, then an error
    /// frame, then the received frame `rx` yields (called only when neither
    /// is waiting; a frame and its RX timestamp). `None` when stopped
    /// (`rx` is not called) or nothing is waiting. The overflow flag rides
    /// on whatever frame goes next. An error frame carries `now_us` (the
    /// delivery time, not the poll that saw the change) and goes ahead of
    /// received frames already in the ring.
    pub fn next_in(
        &mut self,
        buf: &mut [u8],
        now_us: u32,
        rx: impl FnOnce() -> Option<(CanFrame, u32)>,
    ) -> Option<usize> {
        if !self.started || buf.len() < self.frame_len() {
            return None;
        }
        let (mut hf, kind) = if let Some(hf) = self.take_echo() {
            (hf, 0)
        } else if let Some(f) = self.errors.pop() {
            let hf = HostFrame {
                echo_id: ECHO_ID_RX,
                frame: f,
                channel: 0,
                flags: 0,
                timestamp_us: now_us,
            };
            (hf, 1)
        } else {
            let (frame, ts) = rx()?;
            let hf = HostFrame {
                echo_id: ECHO_ID_RX,
                frame,
                channel: 0,
                flags: 0,
                timestamp_us: ts,
            };
            (hf, 2)
        };
        if self.overflow {
            hf.flags |= FLAG_OVERFLOW;
            self.overflow = false;
        }
        match kind {
            1 => self.stats.error_frames = self.stats.error_frames.wrapping_add(1),
            2 => self.stats.rx = self.stats.rx.wrapping_add(1),
            _ => {}
        }
        hf.encode(buf, self.timestamps)
    }
}

impl GsUsb {
    /// The oldest echo; its slot is the kernel's again once the transfer
    /// is on the endpoint (a frame with this id can only follow the echo).
    fn take_echo(&mut self) -> Option<HostFrame> {
        while let Some(id) = self.echo_order.pop() {
            if let Some(slot) = self.slots.get_mut(usize::from(id))
                && let Slot::Echo(hf) = *slot
            {
                *slot = Slot::Free;
                return Some(hf);
            }
        }
        None
    }
}

/// TX and/or RX bits of an error level from the counters (both when
/// neither counter reaches it: the controller's flag decided).
fn direction_bits(s: BusStatus, level: u8, tx: u8, rx: u8) -> u8 {
    let mut b = 0;
    if s.tx_err >= level {
        b |= tx;
    }
    if s.rx_err >= level {
        b |= rx;
    }
    if b == 0 { tx | rx } else { b }
}

fn channel(ctl: Control) -> Result<(), Refusal> {
    if ctl.value == 0 {
        Ok(())
    } else {
        Err(Refusal::Channel)
    }
}

fn expect_len(data: &[u8], n: usize) -> Result<(), Refusal> {
    if data.len() == n {
        Ok(())
    } else {
        Err(Refusal::Length)
    }
}

fn word(data: &[u8], i: usize) -> Result<u32, Refusal> {
    le32(data, i.saturating_mul(4)).ok_or(Refusal::Length)
}

/// Writes `words` little-endian; refused when wLength asks for less than
/// the whole structure (a longer wLength gets the structure, a short
/// transfer).
fn answer(ctl: Control, buf: &mut [u8], words: &[u32]) -> Result<usize, Refusal> {
    let n = words.len().saturating_mul(4);
    if usize::from(ctl.length) < n || buf.len() < n {
        return Err(Refusal::Length);
    }
    for (i, w) in words.iter().enumerate() {
        put32(buf, i.saturating_mul(4), *w).ok_or(Refusal::Length)?;
    }
    Ok(n)
}

#[cfg(test)]
#[path = "gs_usb_tests.rs"]
mod tests;
