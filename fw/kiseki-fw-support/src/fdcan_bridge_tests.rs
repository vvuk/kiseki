// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#![allow(clippy::indexing_slicing, clippy::arithmetic_side_effects)]

extern crate std;
use super::*;
use std::vec::Vec;

#[test]
fn layout_matches_the_proposal_and_fits() {
    use layout::*;
    // docs/can-bridge-proposal.md "Firmware (H723)": 2 + 128 + 16 + 32 + 56.
    assert_eq!(STD_FILTER_SA, 0);
    assert_eq!(RX0_SA, 2);
    assert_eq!(RX1_SA, 2 + 128);
    assert_eq!(TX_EVENT_SA, 2 + 128 + 16);
    assert_eq!(TX_SA, 2 + 128 + 16 + 32);
    assert_eq!(END, 234);
    // Sections in order, none overlapping.
    let sections = [
        (STD_FILTER_SA, STD_FILTERS),
        (RX0_SA, RX0 * ELEMENT_WORDS),
        (RX1_SA, RX1 * ELEMENT_WORDS),
        (TX_EVENT_SA, TX_EVENTS * EVENT_WORDS),
        (TX_SA, (TX_DEDICATED + TX_FIFO) * ELEMENT_WORDS),
    ];
    for w in sections.windows(2) {
        assert_eq!(w[0].0 + w[0].1, w[1].0);
    }
    // Every word an element can address (the highest index of each
    // section) is inside the message RAM.
    const {
        assert!(RX0_SA + (RX0 - 1) * ELEMENT_WORDS + 3 < RAM_WORDS);
        assert!(TX_EVENT_SA + (TX_EVENTS - 1) * EVENT_WORDS + 1 < RAM_WORDS);
        assert!(TX_SA + (TX_DEDICATED + TX_FIFO - 1) * ELEMENT_WORDS + 3 < RAM_WORDS);
        assert!(TX_EVENTS >= ECHO_SLOTS && TX_FIFO >= ECHO_SLOTS);
    }
}

#[test]
fn tx_elements_encode_identifier_flags_marker_and_data() {
    let f = CanFrame::new(0x123, false, false, &[1, 2, 3]);
    let w = tx_element(&f, 0x5a);
    assert_eq!(w[0], 0x123 << 18);
    assert_eq!(w[1], (0x5a << 24) | (1 << 23) | (3 << 16));
    assert_eq!(w[2], u32::from_le_bytes([1, 2, 3, 0]));
    assert_eq!(w[3], 0);

    let f = CanFrame::new(0x1abc_def0, true, false, &[9, 8, 7, 6, 5, 4, 3, 2]);
    let w = tx_element(&f, 0xff);
    assert_eq!(w[0], (1 << 30) | 0x1abc_def0);
    assert_eq!(w[1], (0xff << 24) | (1 << 23) | (8 << 16));
    assert_eq!(w[2], u32::from_le_bytes([9, 8, 7, 6]));
    assert_eq!(w[3], u32::from_le_bytes([5, 4, 3, 2]));
    assert!(!is_fd(w[1]));

    // Remote frame with a DLC and no data.
    let mut f = CanFrame::new(0x7ff, false, true, &[]);
    f.dlc = 4;
    let w = tx_element(&f, 0);
    assert_eq!(w[0], (1 << 29) | (0x7ff << 18));
    assert_eq!(w[1], (1 << 23) | (4 << 16));

    // A DLC above 8 is capped (GsUsb refuses it before; defence only).
    let mut f = CanFrame::new(1, false, false, &[0; 8]);
    f.dlc = 15;
    assert_eq!((tx_element(&f, 0)[1] >> 16) & 0xf, 8);
}

#[test]
fn rx_elements_decode_to_linux_frames() {
    // Standard data frame, timestamp 0xbeef, ANMF and a filter index set
    // (ignored), data past the DLC in RAM ignored.
    let w = [
        0x321 << 18,
        (1 << 31) | (0x7f << 24) | (2 << 16) | 0xbeef,
        u32::from_le_bytes([0xaa, 0xbb, 0xcc, 0xdd]),
        0xffff_ffff,
    ];
    let (f, ts) = rx_element(w);
    assert_eq!(ts, 0xbeef);
    assert_eq!(f.can_id, 0x321);
    assert_eq!(f.dlc, 2);
    assert_eq!(f.data, [0xaa, 0xbb, 0, 0, 0, 0, 0, 0]);

    // Extended remote frame: no data.
    let w = [(1 << 30) | (1 << 29) | 0x1234_5678, 8 << 16, !0, !0];
    let (f, _) = rx_element(w);
    assert_eq!(f.can_id, can_id::EFF | can_id::RTR | 0x1234_5678);
    assert_eq!(f.dlc, 8);
    assert_eq!(f.data, [0; 8]);

    // Classic DLC 9..15: eight bytes.
    for dlc in 9..16u32 {
        let (f, _) = rx_element([0, dlc << 16, 0x0403_0201, 0x0807_0605]);
        assert_eq!(f.dlc, 8);
        assert_eq!(f.data, [1, 2, 3, 4, 5, 6, 7, 8]);
    }

    // ESI and stray low bits of a standard identifier do not leak in.
    let (f, _) = rx_element([(1 << 31) | (0x7ff << 18) | 0x3_ffff, 0, 0, 0]);
    assert_eq!(f.can_id, 0x7ff);
}

#[test]
fn tx_and_rx_elements_agree() {
    // What the bridge transmits decodes back to the same frame when it is
    // received elsewhere (word 0 and the DLC field are the same layout).
    let frames = [
        CanFrame::new(0, false, false, &[]),
        CanFrame::new(0x7ff, false, false, &[1, 2, 3, 4, 5, 6, 7, 8]),
        CanFrame::new(0x1fff_ffff, true, false, &[0x55]),
        CanFrame::new(0x10, true, true, &[]),
    ];
    for f in frames {
        let t = tx_element(&f, 3);
        let (back, _) = rx_element([t[0], t[1] & 0x000f_0000, t[2], t[3]]);
        assert_eq!(back, f, "{f:?}");
    }
}

#[test]
fn tx_events_give_marker_and_timestamp() {
    let w1 = (0x93 << 24) | (0b01 << 22) | (8 << 16) | 0x1234;
    assert_eq!(tx_event(w1), (0x93, 0x1234));
    assert_eq!(tx_event(0), (0, 0));
    assert_eq!(tx_event(!0), (0xff, 0xffff));
}

#[test]
fn timestamps_extend_within_one_wrap() {
    assert_eq!(
        extend_timestamp(1_000_000, (1_000_000u32 & 0xffff) as u16),
        1_000_000
    );
    // 16 us old across a 16-bit wrap.
    assert_eq!(extend_timestamp(0x0001_0005, 0xfff5), 0x0000_fff5);
    // The oldest exact age: 65 535 us.
    assert_eq!(extend_timestamp(0x0005_0000, 0x0001), 0x0004_0001);
    // Across the 32-bit wrap.
    assert_eq!(extend_timestamp(0x0000_0003, 0xfffe), 0xffff_fffe);
    // Every age below a wrap comes back exactly.
    let now = 0x1234_5678u32;
    for age in [0u32, 1, 100, 30_000, 65_535] {
        let t = now - age;
        assert_eq!(extend_timestamp(now, t as u16), t, "age {age}");
    }
}

#[test]
fn bus_status_from_the_registers() {
    assert_eq!(
        bus_status(false, false, false, 3, 4, false),
        BusStatus {
            state: BusState::Active,
            rx_err: 4,
            tx_err: 3,
        }
    );
    assert_eq!(
        bus_status(false, false, true, 96, 0, false).state,
        BusState::Warning
    );
    assert_eq!(
        bus_status(false, true, true, 130, 0, false).state,
        BusState::Passive
    );
    assert_eq!(
        bus_status(true, true, true, 255, 0, false).state,
        BusState::BusOff
    );
    // Receive error passive: the 7-bit counter is reported as 128.
    let s = bus_status(false, true, true, 0, 0x7f, true);
    assert_eq!((s.rx_err, s.tx_err), (128, 0));
    // A REC above 7 bits cannot be read; the field is masked.
    assert_eq!(bus_status(false, false, false, 0, 0xff, false).rx_err, 0x7f);
}

#[test]
fn the_put_index_never_names_a_reserved_buffer() {
    let txfqs = |full: bool, pi: u32| (u32::from(full) << 21) | (pi << 16) | 7;
    for pi in 0..32u32 {
        let want = (2..14).contains(&pi).then_some(pi as usize);
        assert_eq!(fifo_put_index(txfqs(false, pi)), want, "{pi}");
        assert_eq!(fifo_put_index(txfqs(true, pi)), None, "full {pi}");
    }
}

/// A put index not yet moved past the frame just added (a running Tx scan:
/// TXFQS lags TXBRP) is no room; a free element is used.
#[test]
fn the_put_index_of_a_pending_buffer_is_no_room() {
    let txfqs = |full: bool, pi: u32| (u32::from(full) << 21) | (pi << 16) | 7;
    for pi in 2..14u32 {
        let i = pi as usize;
        assert_eq!(fifo_free_put_index(txfqs(false, pi), 0), Some(i));
        // Its own add request still pending: no room.
        assert_eq!(fifo_free_put_index(txfqs(false, pi), 1 << pi), None, "{pi}");
        // Other buffers pending (the dedicated ones, the FIFO's older
        // elements) do not matter.
        assert_eq!(
            fifo_free_put_index(txfqs(false, pi), !(1u32 << pi)),
            Some(i),
            "{pi}"
        );
        assert_eq!(fifo_free_put_index(txfqs(true, pi), 0), None);
    }
    // Outside the FIFO: refused whatever TXBRP says.
    assert_eq!(fifo_free_put_index(txfqs(false, 0), 0), None);
    assert_eq!(fifo_free_put_index(txfqs(false, 14), 0), None);
}

#[test]
fn ccfg_bypass_sets_bcc_and_divides_by_one() {
    // Both reset values RM0468 Rev 3 gives (p. 2628: 0x0000_0004 in the
    // register description, 0 in the register map).
    assert_eq!(ccfg_bypass(0), 0x40);
    assert_eq!(ccfg_bypass(0x4), 0x44);
    // SWR never written 1 (it would reset the calibration FSM), CDIV 0.
    assert_eq!(ccfg_bypass(0xffff_ffff), 0x7ff0_ffff);
    assert_eq!(ccfg_bypass(0x000f_0000) & 0x000f_0000, 0);
}

/// FDCAN_CCCR as RM0468 describes it: a written INIT reads back after
/// `delay` reads; CCE can be set only while INIT reads 1 and clears with
/// INIT.
struct Model {
    reg: u32,
    pending_init: Option<(bool, u32)>,
    delay: u32,
    /// INIT never reads back (no kernel clock).
    deaf: bool,
    writes: Vec<u32>,
}

impl Model {
    fn new(reg: u32, delay: u32) -> Self {
        Self {
            reg,
            pending_init: None,
            delay,
            deaf: false,
            writes: Vec::new(),
        }
    }
}

impl Cccr for Model {
    fn read(&mut self) -> u32 {
        if let Some((v, n)) = self.pending_init {
            if self.deaf {
            } else if n == 0 {
                if v {
                    self.reg |= CCCR_INIT;
                } else {
                    self.reg &= !(CCCR_INIT | CCCR_CCE);
                }
                self.pending_init = None;
            } else {
                self.pending_init = Some((v, n - 1));
            }
        }
        self.reg
    }
    fn write(&mut self, v: u32) {
        self.writes.push(v);
        let init = v & CCCR_INIT != 0;
        if init != (self.reg & CCCR_INIT != 0) {
            self.pending_init = Some((init, self.delay));
        }
        // CCE follows the write only while INIT reads 1.
        let cce = if self.reg & CCCR_INIT != 0 {
            v & CCCR_CCE
        } else {
            0
        };
        self.reg = (self.reg & CCCR_INIT) | (v & !(CCCR_INIT | CCCR_CCE)) | cce;
    }
}

#[test]
fn enter_config_sets_init_then_cce_and_keeps_other_bits() {
    // Running (INIT 0) with DAR (bit 6) and TXP (bit 14) set.
    let other = (1 << 6) | (1 << 14);
    let mut m = Model::new(other, 5);
    assert!(enter_config(&mut m, SPIN_LIMIT));
    assert_eq!(m.reg, other | CCCR_INIT | CCCR_CCE);
    // CCE was asked for only after INIT read back.
    assert_eq!(m.writes[0] & CCCR_CCE, 0);
    assert!(m.writes.iter().all(|w| w & other == other));
    // Again from INIT+CCE: nothing changes.
    assert!(enter_config(&mut m, SPIN_LIMIT));
    assert_eq!(m.reg, other | CCCR_INIT | CCCR_CCE);
}

#[test]
fn leave_init_clears_init_and_cce() {
    let mut m = Model::new(CCCR_INIT | CCCR_CCE | (1 << 6), 7);
    assert!(leave_init(&mut m, SPIN_LIMIT));
    assert_eq!(m.reg, 1 << 6);
    // After bus off (INIT set by the controller, CCE clear) the same call
    // is the recovery.
    let mut m = Model::new(CCCR_INIT, 3);
    assert!(leave_init(&mut m, SPIN_LIMIT));
    assert_eq!(m.reg, 0);
}

#[test]
fn sequences_give_up_after_the_spin_limit() {
    let mut m = Model::new(0, 0);
    m.deaf = true;
    assert!(!enter_config(&mut m, 50));
    // CCE never asked for while INIT did not read back.
    assert!(m.writes.iter().all(|w| w & CCCR_CCE == 0));
    let mut m = Model::new(CCCR_INIT | CCCR_CCE, 0);
    m.deaf = true;
    assert!(!leave_init(&mut m, 50));
    // A slow but working controller inside the limit.
    let mut m = Model::new(0, 49);
    assert!(enter_config(&mut m, 50));
}
