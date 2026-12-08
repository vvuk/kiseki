// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The FDCAN side of the CAN bridge that needs no hardware
//! (`docs/can-bridge-proposal.md`, slice 2; the firmware's driver is
//! `kiseki-fw-stm32/src/can_bridge.rs`): the message RAM layout of FDCAN1,
//! the element formats, the controller's INIT/CCE sequences over a register
//! trait, the timestamp extension, the bus state from the status registers
//! and the clock calibration unit's bypass value. Host-tested here.
//!
//! References: RM0468 Rev 3 (STM32H723/733, H725/735, H730), chapter 61
//! "Controller area network with flexible data rate (FDCAN)":
//!
//! * message RAM: 10 KiB shared by FDCAN1..3, 2560 words (61.4.2,
//!   p. 2516); start-address fields are word offsets into it (the PAC's
//!   `set_*sa` setters take the word offset);
//! * Rx FIFO element (Table 515, p. 2556), Tx buffer element (Table 517,
//!   p. 2558), Tx event FIFO element (Table 519, p. 2560); a standard
//!   identifier sits in ID[28:18] of each;
//! * Tx FIFO put index: in the mixed dedicated + FIFO configuration the put
//!   and get indices count Tx buffers from the first dedicated one
//!   (FDCAN_TXFQS note, p. 2596), and the element is at TBSA + 4 x TFQPI
//!   (p. 2525);
//! * INIT and CCE (61.4.1, pp. 2507-2508; FDCAN_CCCR, p. 2570): CCE can be
//!   set only while INIT is set and clears by itself when INIT is cleared;
//!   setting CCE resets the Rx FIFO, Tx FIFO, pending-request and Tx event
//!   FIFO status; a write to INIT is read back only after the clock-domain
//!   synchronisation, so each step waits (bounded) for the read-back;
//! * FDCAN_PSR (61.5.13, p. 2575) and FDCAN_ECR (61.5.12, p. 2574): bus off, error passive,
//!   error warning, the counters;
//! * the clock calibration unit (61.4.5-61.4.6, pp. 2529-2532; FDCAN_CCU_CCFG
//!   p. 2628): BCC = 1 bypasses it, CDIV = 0 divides by one.

use crate::gs_usb::{BusState, BusStatus, CanFrame, ECHO_SLOTS, can_id};

/// FDCAN1's message RAM layout, in 32-bit words from the start of the
/// message RAM (FDCAN2 and FDCAN3 are unused on the boards that bridge).
pub mod layout {
    /// Words of the message RAM (RM0468 Rev 3, 61.4.2, p. 2516).
    pub const RAM_WORDS: usize = 2560;
    /// Standard ID filter elements, reserved for the local stop listener
    /// (blt-q5qq) and not enabled by the bridge (`SIDFC.LSS` = 0): every
    /// frame goes through the global filter into Rx FIFO 0.
    pub const STD_FILTERS: usize = 2;
    /// Rx FIFO 0: every received frame.
    pub const RX0: usize = 32;
    /// Rx FIFO 1: reserved for the local listener (blt-q5qq); no filter
    /// routes a frame there yet.
    pub const RX1: usize = 4;
    /// Tx event FIFO.
    pub const TX_EVENTS: usize = 16;
    /// Dedicated Tx buffers 0 and 1: reserved for the bridge's own
    /// broadcasts (blt-q5qq); never written by the bridge.
    pub const TX_DEDICATED: usize = 2;
    /// Tx FIFO: forwarded host frames.
    pub const TX_FIFO: usize = 12;

    /// Words per Rx element and per Tx buffer (8-byte data fields).
    pub const ELEMENT_WORDS: usize = 4;
    /// Words per Tx event element.
    pub const EVENT_WORDS: usize = 2;

    /// Standard filter list start.
    pub const STD_FILTER_SA: usize = 0;
    /// Extended filter list start (no extended filters: `XIDFC.LSE` = 0).
    pub const EXT_FILTER_SA: usize = STD_FILTER_SA + STD_FILTERS;
    /// Rx FIFO 0 start.
    pub const RX0_SA: usize = EXT_FILTER_SA;
    /// Rx FIFO 1 start.
    pub const RX1_SA: usize = RX0_SA + RX0 * ELEMENT_WORDS;
    /// Tx event FIFO start.
    pub const TX_EVENT_SA: usize = RX1_SA + RX1 * ELEMENT_WORDS;
    /// Tx buffers start (dedicated first, then the FIFO).
    pub const TX_SA: usize = TX_EVENT_SA + TX_EVENTS * EVENT_WORDS;
    /// First word after the layout.
    pub const END: usize = TX_SA + (TX_DEDICATED + TX_FIFO) * ELEMENT_WORDS;

    const _: () = assert!(END <= RAM_WORDS);
    // Field ranges (RM0468 Rev 3, 61.5.26 / 61.5.34 / 61.5.44): FIFO sizes
    // 0..=64, Tx buffers 0..=32 together, Tx event FIFO 0..=32, start
    // addresses 14 bits.
    const _: () = assert!(RX0 <= 64 && RX1 <= 64);
    const _: () = assert!(TX_DEDICATED + TX_FIFO <= 32);
    const _: () = assert!(TX_EVENTS <= 32);
    const _: () = assert!(END < (1 << 14));
}

// The slice-1 rule (`gs_usb` module docs): the TX event FIFO, and so the
// Tx FIFO whose frames it reports, hold at least the kernel's outstanding
// frames, so no TX event can be lost.
const _: () = assert!(layout::TX_EVENTS >= ECHO_SLOTS);
const _: () = assert!(layout::TX_FIFO >= ECHO_SLOTS);

/// Element word bits (Rx, Tx and Tx event elements share word 0).
mod bits {
    /// Word 0: extended identifier.
    pub const XTD: u32 = 1 << 30;
    /// Word 0: remote frame.
    pub const RTR: u32 = 1 << 29;
    /// Word 0: identifier.
    pub const ID_MASK: u32 = 0x1fff_ffff;
    /// Word 0: a standard identifier's shift.
    pub const STD_SHIFT: u32 = 18;
    /// Word 1 of a Tx buffer: store a Tx event.
    pub const EFC: u32 = 1 << 23;
    /// Word 1: FD format (never set by the bridge; classic CAN only).
    pub const FDF: u32 = 1 << 21;
    /// Word 1: DLC shift.
    pub const DLC_SHIFT: u32 = 16;
    /// Word 1: message marker shift.
    pub const MM_SHIFT: u32 = 24;
}

/// The Tx buffer element for `f` with message marker `marker` and a Tx
/// event requested: classic CAN (FDF, BRS, ESI clear), the data in words 2
/// and 3 (bytes past the DLC as the frame holds them; `GsUsb` zeroes them).
/// The DLC is capped at 8 (`GsUsb` refuses larger ones before this).
pub fn tx_element(f: &CanFrame, marker: u8) -> [u32; 4] {
    let mut w0 = if f.extended() {
        bits::XTD | (f.id() & bits::ID_MASK)
    } else {
        (f.id() & can_id::SFF_MASK) << bits::STD_SHIFT
    };
    if f.remote() {
        w0 |= bits::RTR;
    }
    let dlc = u32::from(f.dlc.min(8));
    let w1 = (u32::from(marker) << bits::MM_SHIFT) | bits::EFC | (dlc << bits::DLC_SHIFT);
    let [d0, d1, d2, d3, d4, d5, d6, d7] = f.data;
    [
        w0,
        w1,
        u32::from_le_bytes([d0, d1, d2, d3]),
        u32::from_le_bytes([d4, d5, d6, d7]),
    ]
}

/// A received Rx FIFO element: the frame (Linux `can_id` encoding) and the
/// 16-bit start-of-frame timestamp. Classic CAN: a DLC of 9..15 means 8
/// bytes (RM0468 Table 516) and is reported as 8; bytes past the DLC are
/// zeroed, and a remote frame carries none.
pub fn rx_element(w: [u32; 4]) -> (CanFrame, u16) {
    let [w0, w1, w2, w3] = w;
    let extended = w0 & bits::XTD != 0;
    let remote = w0 & bits::RTR != 0;
    let id = if extended {
        w0 & bits::ID_MASK
    } else {
        (w0 >> bits::STD_SHIFT) & can_id::SFF_MASK
    };
    let dlc = (((w1 >> bits::DLC_SHIFT) & 0x0f) as u8).min(8);
    let [d0, d1, d2, d3] = w2.to_le_bytes();
    let [d4, d5, d6, d7] = w3.to_le_bytes();
    let all = [d0, d1, d2, d3, d4, d5, d6, d7];
    let mut f = CanFrame::new(id, extended, remote, &[]);
    f.dlc = dlc;
    if !remote {
        for (i, (d, s)) in f.data.iter_mut().zip(all).enumerate() {
            if i < usize::from(dlc) {
                *d = s;
            }
        }
    }
    (f, (w1 & 0xffff) as u16)
}

/// A Tx event element's word 1: the message marker and the 16-bit
/// start-of-frame timestamp.
pub const fn tx_event(w1: u32) -> (u8, u16) {
    ((w1 >> bits::MM_SHIFT) as u8, (w1 & 0xffff) as u16)
}

/// Whether a Tx buffer element left the controller in FD format; the
/// bridge never asks for one, so a set bit is a configuration fault for the
/// log.
pub const fn is_fd(w1: u32) -> bool {
    w1 & bits::FDF != 0
}

/// A 16-bit timestamp (TIM3's counter, 1 MHz, `TSCC.TSS` = external)
/// extended to the 32-bit microsecond counter `now_us`, whose low 16 bits
/// are TIM3's counter: the latest time at or before `now_us` with those low
/// bits. Exact while the stamp is less than 65.536 ms old.
pub const fn extend_timestamp(now_us: u32, ts16: u16) -> u32 {
    let age = (now_us as u16).wrapping_sub(ts16);
    now_us.wrapping_sub(age as u32)
}

/// The bus state from FDCAN_PSR's BO/EP/EW and FDCAN_ECR's counters
/// (`rp`: the receive error counter reached the passive level; `rec` is 7
/// bits and then reported as 128).
pub fn bus_status(
    bus_off: bool,
    passive: bool,
    warning: bool,
    tec: u8,
    rec: u8,
    rp: bool,
) -> BusStatus {
    let state = if bus_off {
        BusState::BusOff
    } else if passive {
        BusState::Passive
    } else if warning {
        BusState::Warning
    } else {
        BusState::Active
    };
    BusStatus {
        state,
        rx_err: if rp { 128 } else { rec & 0x7f },
        tx_err: tec,
    }
}

/// The Tx buffer index a forwarded frame goes to, from FDCAN_TXFQS: the put
/// index while the FIFO is not full and the index lies inside the Tx FIFO
/// (never a reserved dedicated buffer); `None` otherwise.
pub const fn fifo_put_index(txfqs: u32) -> Option<usize> {
    const TFQF: u32 = 1 << 21;
    if txfqs & TFQF != 0 {
        return None;
    }
    let pi = ((txfqs >> 16) & 0x1f) as usize;
    if pi < layout::TX_DEDICATED || pi >= layout::TX_DEDICATED + layout::TX_FIFO {
        None
    } else {
        Some(pi)
    }
}

/// The Tx FIFO element a forwarded frame may be written to: the
/// [`fifo_put_index`] of FDCAN_TXFQS, and only while that buffer has no
/// pending add request (its FDCAN_TXBRP bit clear). TXFQS follows TXBRP,
/// and "the effect of add/cancellation requests may be delayed due to a
/// running Tx scan" (RM0468 Rev 3, FDCAN_TXFQS, p. 2595): a put index that
/// still names the buffer of the frame just added is "no room now" (the
/// caller does not read the next host frame), never an overwrite of a
/// pending element, which would lose that frame and its echo.
pub const fn fifo_free_put_index(txfqs: u32, txbrp: u32) -> Option<usize> {
    match fifo_put_index(txfqs) {
        Some(i) if txbrp & (1 << i) == 0 => Some(i),
        _ => None,
    }
}

/// FDCAN_CCU_CCFG with the calibration bypassed: BCC = 1, CDIV = 0 (divide
/// by one), SWR written 0; OCPM, CFL and TQBT keep their value (unused when
/// bypassed).
pub const fn ccfg_bypass(old: u32) -> u32 {
    const SWR: u32 = 1 << 31;
    const CDIV: u32 = 0xf << 16;
    const BCC: u32 = 1 << 6;
    (old & !(SWR | CDIV)) | BCC
}

/// FDCAN_CCCR.INIT.
pub const CCCR_INIT: u32 = 1 << 0;
/// FDCAN_CCCR.CCE.
pub const CCCR_CCE: u32 = 1 << 1;

/// Register polls per wait of an INIT or CCE change. The change crosses
/// from the APB clock to the FDCAN kernel clock (25 MHz on the Manta) and
/// back, a few kernel clocks; a poll costs at least a few APB1 cycles
/// (100 MHz), so 10 000 polls are 100 us or more, far beyond it, and at
/// most about 1 ms at 100 CPU cycles per poll (400 MHz), in thread mode.
pub const SPIN_LIMIT: u32 = 10_000;

/// FDCAN_CCCR, for the INIT/CCE sequences.
pub trait Cccr {
    /// Read FDCAN_CCCR.
    fn read(&mut self) -> u32;
    /// Write FDCAN_CCCR.
    fn write(&mut self, v: u32);
}

fn wait(spin: u32, mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..spin {
        if done() {
            return true;
        }
    }
    done()
}

/// Off the bus with the configuration open: INIT, wait for it, then CCE
/// (pending Tx requests, the Tx FIFO and Tx event FIFO status and the Rx
/// FIFO status are reset then). `false` if INIT or CCE did not read back
/// within `spin` polls. Other CCCR bits keep their value.
pub fn enter_config<R: Cccr>(r: &mut R, spin: u32) -> bool {
    let v = r.read();
    r.write(v | CCCR_INIT);
    if !wait(spin, || r.read() & CCCR_INIT != 0) {
        return false;
    }
    let v = r.read();
    r.write(v | CCCR_INIT | CCCR_CCE);
    wait(spin, || {
        r.read() & (CCCR_INIT | CCCR_CCE) == CCCR_INIT | CCCR_CCE
    })
}

/// Back on the bus: INIT cleared (CCE clears with it), then wait for INIT
/// to read 0. `false` if it did not within `spin` polls.
pub fn leave_init<R: Cccr>(r: &mut R, spin: u32) -> bool {
    let v = r.read();
    r.write(v & !(CCCR_INIT | CCCR_CCE));
    wait(spin, || r.read() & CCCR_INIT == 0)
}

#[cfg(test)]
#[path = "fdcan_bridge_tests.rs"]
mod tests;
