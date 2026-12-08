// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#![allow(clippy::indexing_slicing, clippy::arithmetic_side_effects)]

extern crate std;

use super::*;
use std::vec::Vec;

const FCLK: u32 = 25_000_000;

fn cfg(hw_timestamp: bool, get_state: bool) -> Config {
    Config {
        interface: 0,
        sw_version: 2,
        hw_version: 1,
        limits: Limits::fdcan(FCLK),
        hw_timestamp,
        get_state,
    }
}

fn ctl(request: u8, value: u16, index: u16, length: u16) -> Control {
    Control {
        request,
        value,
        index,
        length,
    }
}

fn words(w: &[u32]) -> Vec<u8> {
    w.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// 1 Mbit/s at 25 MHz: 25 tq, 75 % sample point.
const T_1M: [u32; 5] = [9, 9, 6, 1, 1];

fn set_timing(g: &mut GsUsb, t: [u32; 5]) -> OutReply {
    g.control_out(ctl(request::BITTIMING, 0, 0, 20), &words(&t))
}

fn mode(g: &mut GsUsb, m: u32, flags: u32) -> OutReply {
    g.control_out(ctl(request::MODE, 0, 0, 8), &words(&[m, flags]))
}

fn started(hw_ts: bool) -> GsUsb {
    let mut g = GsUsb::new(cfg(true, true));
    assert_eq!(set_timing(&mut g, T_1M), OutReply::Accepted(Command::None));
    let flags = if hw_ts { feature::HW_TIMESTAMP } else { 0 };
    assert!(matches!(
        mode(&mut g, 1, flags),
        OutReply::Accepted(Command::Start(_))
    ));
    g
}

fn host(echo_id: u32, frame: CanFrame) -> Vec<u8> {
    let hf = HostFrame {
        echo_id,
        frame,
        channel: 0,
        flags: 0,
        timestamp_us: 0,
    };
    let mut b = [0u8; FRAME_LEN];
    assert_eq!(hf.encode(&mut b, false), Some(FRAME_LEN));
    b.to_vec()
}

fn std_frame(id: u32) -> CanFrame {
    CanFrame::new(id, false, false, &[1, 2, 3])
}

/// Drains the IN side: (decoded frames, their lengths).
fn drain(g: &mut GsUsb) -> Vec<(HostFrame, usize)> {
    let mut out = Vec::new();
    for _ in 0..64 {
        let mut buf = [0u8; 64];
        match g.next_in(&mut buf, 7, || None) {
            Some(n) => out.push((HostFrame::decode(&buf[..n]).unwrap(), n)),
            None => break,
        }
    }
    out
}

// ---- bit timing ------------------------------------------------------

#[test]
fn nbtp_word_matches_the_reset_value_layout() {
    // RM0468 p. 2571: reset 0x0600_0A03 = NSJW 3, NBRP 0, NTSEG1 10, NTSEG2 3.
    let t = BitTiming {
        prescaler: 1,
        seg1: 11,
        seg2: 4,
        sjw: 4,
    };
    assert_eq!(t.nbtp(), 0x0600_0a03);
    let max = BitTiming {
        prescaler: 512,
        seg1: 256,
        seg2: 128,
        sjw: 128,
    };
    assert_eq!(max.nbtp(), 0xffff_ff7f);
}

#[test]
fn fdcan_limits_keep_every_bit_inside_4_to_81_quanta() {
    let l = Limits::fdcan(FCLK);
    assert!(l.fit_hardware());
    assert_eq!(1 + l.tseg1_min + l.tseg2_min, 4);
    assert_eq!(1 + l.tseg1_max + l.tseg2_max, 81);
    // The field widths alone allow 385 tq: not inside the FDCAN's range.
    let wide = Limits {
        tseg1_min: 1,
        tseg1_max: 256,
        tseg2_max: 128,
        sjw_max: 128,
        ..l
    };
    assert!(!wide.fit_hardware());
    assert!(!Limits { fclk_can: 0, ..l }.fit_hardware());
    assert!(!Limits { brp_inc: 0, ..l }.fit_hardware());
    assert!(!Limits { brp_max: 513, ..l }.fit_hardware());
}

#[test]
fn common_rates_have_an_exact_timing_inside_the_fdcan_limits() {
    let l = Limits::fdcan(FCLK);
    for rate in [1_000_000u32, 500_000, 250_000, 125_000] {
        // Any prescaler giving an exact quanta count inside the limits:
        // the kernel then finds one, so no rate is refused.
        let found = (l.brp_min..=l.brp_max).any(|brp| {
            let per = FCLK / rate;
            if !per.is_multiple_of(brp) {
                return false;
            }
            let tq = per / brp;
            let tseg2 = (tq / 5).max(1);
            let tseg1 = tq - 1 - tseg2;
            let raw = RawTiming {
                prop_seg: tseg1 / 2,
                phase_seg1: tseg1 - tseg1 / 2,
                phase_seg2: tseg2,
                sjw: 1,
                brp,
            };
            validate_timing(&raw, &l).is_some_and(|t| t.bitrate(FCLK) == rate)
        });
        assert!(found, "{rate}");
    }
}

/// Every timing the advertised limits allow is accepted and maps to an
/// NBTP word whose fields are the values minus one: whatever split of the
/// rate the kernel picks inside BT_CONST, MODE start can apply it.
/// Exhaustive over TSEG1, TSEG2 and SJW, prescalers at the edges and
/// between, two splits of TSEG1 into prop_seg and phase_seg1.
#[test]
fn every_timing_inside_the_advertised_limits_is_accepted() {
    let l = Limits::fdcan(FCLK);
    let mut n = 0u32;
    for brp in [1, 2, 3, 5, 64, 255, 256, 257, 511, 512] {
        for tseg1 in l.tseg1_min..=l.tseg1_max {
            for tseg2 in l.tseg2_min..=l.tseg2_max {
                for sjw in 1..=l.sjw_max.min(tseg2) {
                    for prop in [0, tseg1 / 2] {
                        let raw = RawTiming {
                            prop_seg: prop,
                            phase_seg1: tseg1 - prop,
                            phase_seg2: tseg2,
                            sjw,
                            brp,
                        };
                        let t = validate_timing(&raw, &l).unwrap_or_else(|| panic!("{raw:?}"));
                        let w = t.nbtp();
                        assert_eq!(w >> 25, sjw - 1, "{raw:?}");
                        assert_eq!((w >> 16) & 0x1ff, brp - 1, "{raw:?}");
                        assert_eq!((w >> 8) & 0xff, tseg1 - 1, "{raw:?}");
                        assert_eq!(w & 0x80, 0, "reserved bit 7");
                        assert_eq!(w & 0x7f, tseg2 - 1, "{raw:?}");
                        n += 1;
                    }
                }
            }
        }
    }
    assert_eq!(n, 10 * 63 * 136 * 2);
}

#[test]
fn timing_split_sums_prop_and_phase1_into_tseg1() {
    let l = Limits::fdcan(FCLK);
    let a = validate_timing(
        &RawTiming {
            prop_seg: 9,
            phase_seg1: 9,
            phase_seg2: 6,
            sjw: 1,
            brp: 1,
        },
        &l,
    )
    .unwrap();
    let b = validate_timing(
        &RawTiming {
            prop_seg: 0,
            phase_seg1: 18,
            phase_seg2: 6,
            sjw: 1,
            brp: 1,
        },
        &l,
    )
    .unwrap();
    assert_eq!(a, b);
    assert_eq!(
        a,
        BitTiming {
            prescaler: 1,
            seg1: 18,
            seg2: 6,
            sjw: 1
        }
    );
    assert_eq!(a.quanta(), 25);
    assert_eq!(a.bitrate(FCLK), 1_000_000);
    assert_eq!(a.sample_point_permille(), 760);
    // NTSEG1 = 17, NTSEG2 = 5, NBRP 0, NSJW 0.
    assert_eq!(a.nbtp(), 0x0000_1105);
}

#[test]
fn timing_edges_have_no_off_by_one() {
    let l = Limits::fdcan(FCLK);
    let v = |p: u32, p1: u32, p2: u32, sjw: u32, brp: u32| {
        validate_timing(
            &RawTiming {
                prop_seg: p,
                phase_seg1: p1,
                phase_seg2: p2,
                sjw,
                brp,
            },
            &l,
        )
    };
    assert!(v(32, 32, 16, 16, 1).is_some()); // 81 tq, every maximum
    assert!(v(32, 33, 16, 1, 1).is_none()); // tseg1 65
    assert!(v(32, 32, 17, 1, 1).is_none()); // tseg2 17
    assert!(v(1, 1, 1, 1, 1).is_some()); // 4 tq, every minimum
    assert!(v(0, 1, 1, 1, 1).is_none()); // tseg1 1 (3 tq)
    assert!(v(1, 1, 0, 1, 1).is_none()); // tseg2 0
    assert!(v(9, 9, 6, 0, 1).is_none()); // sjw 0
    assert!(v(9, 9, 6, 6, 1).is_some()); // sjw = tseg2
    assert!(v(9, 9, 6, 7, 1).is_none()); // sjw > tseg2
    assert!(v(9, 9, 16, 17, 1).is_none()); // sjw above sjw_max
    assert!(v(9, 9, 6, 1, 0).is_none());
    assert!(v(9, 9, 6, 1, 512).is_some());
    assert!(v(9, 9, 6, 1, 513).is_none());
    assert!(v(u32::MAX, 2, 6, 1, 1).is_none()); // sum overflows
    let l = Limits {
        brp_min: 2,
        brp_inc: 2,
        ..Limits::fdcan(FCLK)
    };
    let r = |brp| RawTiming {
        prop_seg: 9,
        phase_seg1: 9,
        phase_seg2: 6,
        sjw: 1,
        brp,
    };
    assert!(validate_timing(&r(4), &l).is_some());
    assert!(validate_timing(&r(5), &l).is_none());
}

#[test]
fn caller_limits_beyond_the_fdcan_are_still_held_to_it() {
    let wide = Limits {
        tseg1_min: 1,
        tseg1_max: 256,
        tseg2_max: 128,
        sjw_max: 128,
        ..Limits::fdcan(FCLK)
    };
    let r = |tseg1: u32, tseg2| RawTiming {
        prop_seg: tseg1 / 2,
        phase_seg1: tseg1 - tseg1 / 2,
        phase_seg2: tseg2,
        sjw: 1,
        brp: 1,
    };
    assert!(validate_timing(&r(159, 40), &wide).is_none()); // 200 tq
    assert!(validate_timing(&r(64, 17), &wide).is_none()); // 82 tq
    assert!(validate_timing(&r(63, 17), &wide).is_some()); // 81 tq
    assert!(validate_timing(&r(1, 1), &wide).is_none()); // 3 tq
}

// ---- control requests ------------------------------------------------

#[test]
fn host_format_and_device_config_follow_the_interface_number() {
    let mut g = GsUsb::new(Config {
        interface: 3,
        ..cfg(true, true)
    });
    let hf = ctl(request::HOST_FORMAT, 1, 3, 4);
    assert_eq!(
        g.control_out(hf, &0x0000_beefu32.to_le_bytes()),
        OutReply::Accepted(Command::None)
    );
    // Any value: not checked.
    assert_eq!(
        g.control_out(hf, &[0; 4]),
        OutReply::Accepted(Command::None)
    );
    assert_eq!(
        g.control_out(hf, &[0; 3]),
        OutReply::Refused(Refusal::Length)
    );
    assert_eq!(
        g.control_out(hf, &[0; 5]),
        OutReply::Refused(Refusal::Length)
    );
    assert_eq!(
        g.control_out(ctl(request::HOST_FORMAT, 1, 0, 4), &[0; 4]),
        OutReply::NotMine
    );

    let mut buf = [0xaau8; 64];
    let dc = ctl(request::DEVICE_CONFIG, 1, 3, 12);
    assert_eq!(g.control_in(dc, &mut buf, 0), InReply::Data(12));
    assert_eq!(&buf[..12], &[0, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0]);
    assert_eq!(
        g.control_in(ctl(request::DEVICE_CONFIG, 1, 0, 12), &mut buf, 0),
        InReply::NotMine
    );
    assert_eq!(
        g.control_in(ctl(request::DEVICE_CONFIG, 1, 3, 11), &mut buf, 0),
        InReply::Refused(Refusal::Length)
    );
    // A longer wLength gets the structure (short transfer).
    assert_eq!(
        g.control_in(ctl(request::DEVICE_CONFIG, 1, 3, 64), &mut buf, 0),
        InReply::Data(12)
    );
    // Per-channel requests go to wIndex 0 even with interface 3.
    assert_eq!(
        g.control_in(ctl(request::BT_CONST, 0, 3, 40), &mut buf, 0),
        InReply::NotMine
    );
    assert_eq!(
        g.control_in(ctl(request::BT_CONST, 0, 0, 40), &mut buf, 0),
        InReply::Data(40)
    );
}

#[test]
fn bt_const_reports_features_and_limits() {
    let mut buf = [0u8; 64];
    let c = ctl(request::BT_CONST, 0, 0, 40);
    let mut g = GsUsb::new(cfg(true, true));
    assert_eq!(g.control_in(c, &mut buf, 0), InReply::Data(40));
    assert_eq!(
        &buf[..40],
        words(&[(1 << 4) | (1 << 13), FCLK, 2, 64, 1, 16, 16, 1, 512, 1]).as_slice()
    );
    let mut g = GsUsb::new(cfg(false, false));
    assert_eq!(g.control_in(c, &mut buf, 0), InReply::Data(40));
    assert_eq!(&buf[..4], &[0; 4]);
    assert_eq!(
        g.control_in(ctl(request::BT_CONST, 1, 0, 40), &mut buf, 0),
        InReply::Refused(Refusal::Channel)
    );
    assert_eq!(
        g.control_in(ctl(request::BT_CONST, 0, 0, 39), &mut buf, 0),
        InReply::Refused(Refusal::Length)
    );
    // The buffer itself too short.
    assert_eq!(
        g.control_in(c, &mut buf[..39], 0),
        InReply::Refused(Refusal::Length)
    );
}

#[test]
fn timestamp_and_get_state_only_when_offered() {
    let mut buf = [0u8; 64];
    let ts = ctl(request::TIMESTAMP, 0, 0, 4);
    let st = ctl(request::GET_STATE, 0, 0, 12);
    let mut g = GsUsb::new(cfg(false, false));
    assert_eq!(
        g.control_in(ts, &mut buf, 5),
        InReply::Refused(Refusal::Unsupported)
    );
    assert_eq!(
        g.control_in(st, &mut buf, 5),
        InReply::Refused(Refusal::Unsupported)
    );
    let mut g = GsUsb::new(cfg(true, true));
    assert_eq!(g.control_in(ts, &mut buf, 0x1234_5678), InReply::Data(4));
    assert_eq!(&buf[..4], &0x1234_5678u32.to_le_bytes());
    assert_eq!(g.control_in(st, &mut buf, 0), InReply::Data(12));
    assert_eq!(&buf[..12], words(&[4, 0, 0]).as_slice()); // stopped
    assert_eq!(
        g.control_in(ctl(request::GET_STATE, 1, 0, 12), &mut buf, 0),
        InReply::Refused(Refusal::Channel)
    );
    assert_eq!(
        g.control_in(ctl(request::GET_STATE, 0, 0, 8), &mut buf, 0),
        InReply::Refused(Refusal::Length)
    );
}

#[test]
fn requests_not_offered_or_in_the_wrong_direction_are_refused() {
    let mut g = GsUsb::new(cfg(true, true));
    let mut buf = [0u8; 64];
    for r in [
        request::BERR,
        request::IDENTIFY,
        request::GET_USER_ID,
        request::SET_USER_ID,
        request::DATA_BITTIMING,
        request::BT_CONST_EXT,
        request::SET_TERMINATION,
        request::GET_TERMINATION,
        request::BT_CONST,
        request::DEVICE_CONFIG,
        request::GET_STATE,
        request::TIMESTAMP,
        15,
        255,
    ] {
        let c = ctl(r, 0, 0, 4);
        assert_eq!(
            g.control_out(c, &[0; 4]),
            OutReply::Refused(Refusal::Unsupported),
            "{r}"
        );
    }
    for r in [
        request::BITTIMING,
        request::MODE,
        request::HOST_FORMAT,
        request::BERR,
        request::IDENTIFY,
        request::GET_TERMINATION,
        request::BT_CONST_EXT,
        15,
    ] {
        assert_eq!(
            g.control_in(ctl(r, 0, 0, 64), &mut buf, 0),
            InReply::Refused(Refusal::Unsupported),
            "{r}"
        );
    }
}

#[test]
fn bittiming_is_checked_and_stored() {
    let mut g = GsUsb::new(cfg(true, true));
    assert_eq!(g.timing(), None);
    let c = ctl(request::BITTIMING, 0, 0, 20);
    assert_eq!(
        g.control_out(c, &words(&T_1M)[..16]),
        OutReply::Refused(Refusal::Length)
    );
    assert_eq!(
        g.control_out(ctl(request::BITTIMING, 1, 0, 20), &words(&T_1M)),
        OutReply::Refused(Refusal::Channel)
    );
    assert_eq!(
        set_timing(&mut g, [32, 33, 16, 1, 1]),
        OutReply::Refused(Refusal::Timing)
    );
    assert_eq!(g.timing(), None);
    assert_eq!(set_timing(&mut g, T_1M), OutReply::Accepted(Command::None));
    let t = g.timing().unwrap();
    assert_eq!((t.prescaler, t.seg1, t.seg2, t.sjw), (1, 18, 6, 1));
    // A refused one leaves the stored timing alone.
    assert_eq!(
        set_timing(&mut g, [0, 0, 0, 0, 0]),
        OutReply::Refused(Refusal::Timing)
    );
    assert_eq!(g.timing(), Some(t));
}

#[test]
fn mode_state_machine() {
    let mut g = GsUsb::new(cfg(true, true));
    // No timing yet.
    assert_eq!(mode(&mut g, 1, 0), OutReply::Refused(Refusal::NoTiming));
    // Reset while stopped is fine (and tells the caller to stay off).
    assert_eq!(mode(&mut g, 0, 0), OutReply::Accepted(Command::Reset));
    set_timing(&mut g, T_1M);
    g.set_lockout(true);
    assert_eq!(mode(&mut g, 1, 0), OutReply::Refused(Refusal::Lockout));
    g.set_lockout(false);
    assert_eq!(mode(&mut g, 2, 0), OutReply::Refused(Refusal::Mode));
    // Flags not offered: listen-only, loop-back, FD, berr.
    for f in [1 << 0, 1 << 1, 1 << 8, 1 << 12, 1 << 7] {
        assert_eq!(mode(&mut g, 1, f), OutReply::Refused(Refusal::Flags));
    }
    assert_eq!(
        g.control_out(ctl(request::MODE, 0, 0, 8), &[0; 4]),
        OutReply::Refused(Refusal::Length)
    );
    assert_eq!(
        g.control_out(ctl(request::MODE, 1, 0, 8), &words(&[1, 0])),
        OutReply::Refused(Refusal::Channel)
    );
    assert!(!g.is_started());
    let t = g.timing().unwrap();
    assert_eq!(
        mode(&mut g, 1, feature::HW_TIMESTAMP),
        OutReply::Accepted(Command::Start(t))
    );
    assert!(g.is_started());
    // Start again, or a new timing, while started: refused.
    assert_eq!(mode(&mut g, 1, 0), OutReply::Refused(Refusal::Started));
    assert_eq!(
        set_timing(&mut g, [1, 1, 1, 1, 5]),
        OutReply::Refused(Refusal::Started)
    );
    assert_eq!(g.timing(), Some(t));
    assert_eq!(mode(&mut g, 0, 0), OutReply::Accepted(Command::Reset));
    assert!(!g.is_started());
    // The timing survives the reset (kernels up to 6.18 send it only when
    // the rate is set, not at every start).
    assert_eq!(mode(&mut g, 1, 0), OutReply::Accepted(Command::Start(t)));
    // Lockout does not stop a running channel; it blocks the next start.
    g.set_lockout(true);
    assert!(g.is_started());
    mode(&mut g, 0, 0);
    assert_eq!(mode(&mut g, 1, 0), OutReply::Refused(Refusal::Lockout));
}

#[test]
fn hw_timestamp_flag_refused_when_not_offered() {
    let mut g = GsUsb::new(cfg(false, false));
    set_timing(&mut g, T_1M);
    assert_eq!(
        mode(&mut g, 1, feature::HW_TIMESTAMP),
        OutReply::Refused(Refusal::Flags)
    );
    assert!(matches!(
        mode(&mut g, 1, 0),
        OutReply::Accepted(Command::Start(_))
    ));
    assert_eq!(g.frame_len(), FRAME_LEN);
}

// ---- frame size and codec ----------------------------------------------

#[test]
fn frame_size_follows_the_mode_flags_not_the_feature() {
    // Feature offered, MODE without the flag (kernels before 6.1): 20.
    let mut g = started(false);
    assert_eq!(g.frame_len(), FRAME_LEN);
    let mut buf = [0xeeu8; 64];
    let n = g
        .next_in(&mut buf, 0, || Some((std_frame(0x123), 0xdead_beef)))
        .unwrap();
    assert_eq!(n, 20);
    assert_eq!(buf[20], 0xee, "nothing written past 20 bytes");
    // With the flag: 24, the timestamp last.
    let mut g = started(true);
    assert_eq!(g.frame_len(), FRAME_LEN_TS);
    let n = g
        .next_in(&mut buf, 0, || Some((std_frame(0x123), 0xdead_beef)))
        .unwrap();
    assert_eq!(n, 24);
    assert_eq!(&buf[20..24], &0xdead_beefu32.to_le_bytes());
    // Echoes and error frames too.
    for hw_ts in [false, true] {
        let mut g = started(hw_ts);
        let HostOut::Transmit { marker, .. } = g.host_frame(&host(0, std_frame(1)), 0, g.session())
        else {
            panic!()
        };
        g.tx_done(marker, 1);
        g.bus_status(BusStatus {
            state: BusState::BusOff,
            rx_err: 0,
            tx_err: 255,
        });
        let f = drain(&mut g);
        assert_eq!(f.len(), 2);
        let want = if hw_ts { 24 } else { 20 };
        assert!(f.iter().all(|(_, n)| *n == want));
    }
    // A reset and a start without the flag go back to 20.
    let mut g = started(true);
    mode(&mut g, 0, 0);
    mode(&mut g, 1, 0);
    assert_eq!(g.frame_len(), FRAME_LEN);
    // A buffer shorter than the frame gets nothing (and loses nothing).
    let mut g = started(true);
    g.host_frame(&host(0, std_frame(1)), 0, g.session());
    let mut small = [0u8; 20];
    assert_eq!(g.next_in(&mut small, 0, || None), None);
}

#[test]
fn host_frame_codec_round_trip() {
    let hf = HostFrame {
        echo_id: 7,
        frame: CanFrame::new(0x1abc_def0, true, false, &[1, 2, 3, 4, 5, 6, 7, 8, 9]),
        channel: 0,
        flags: FLAG_OVERFLOW,
        timestamp_us: 0x0102_0304,
    };
    assert_eq!(hf.frame.dlc, 8);
    assert_eq!(hf.frame.id(), 0x1abc_def0);
    assert!(hf.frame.extended() && !hf.frame.remote());
    let mut b = [0u8; 24];
    assert_eq!(hf.encode(&mut b, true), Some(24));
    assert_eq!(
        b,
        [
            7, 0, 0, 0, 0xf0, 0xde, 0xbc, 0x9a, 8, 0, 1, 0, 1, 2, 3, 4, 5, 6, 7, 8, 4, 3, 2, 1
        ]
    );
    assert_eq!(HostFrame::decode(&b), Some(hf));
    let mut no_ts = hf;
    no_ts.timestamp_us = 0;
    assert_eq!(HostFrame::decode(&b[..20]), Some(no_ts));
    assert_eq!(HostFrame::decode(&b[..19]), None);
    assert_eq!(hf.encode(&mut b[..23], true), None);
    assert_eq!(hf.encode(&mut b[..19], false), None);
    let r = CanFrame::new(0x7ff + 1, false, true, &[]);
    assert_eq!(r.id(), 0);
    assert!(r.remote() && !r.extended());
}

// ---- echoes ------------------------------------------------------------

#[test]
fn a_sent_frame_is_echoed_once_with_its_transmit_time() {
    let mut g = started(true);
    let out = g.host_frame(&host(3, std_frame(0x55)), 100, g.session());
    let HostOut::Transmit { frame, marker } = out else {
        panic!("{out:?}")
    };
    assert_eq!(frame, std_frame(0x55));
    assert_eq!(marker & 0x0f, 3);
    assert_eq!((g.in_flight(), g.queued()), (1, 1));
    // Nothing to the host until the TX event.
    assert!(drain(&mut g).is_empty());
    assert!(g.tx_done(marker, 4242));
    assert!(!g.tx_done(marker, 4243), "a second event finds nothing");
    let f = drain(&mut g);
    assert_eq!(f.len(), 1);
    let (e, _) = f[0];
    assert_eq!(e.echo_id, 3);
    assert_eq!(e.timestamp_us, 4242);
    assert_eq!(e.frame, std_frame(0x55));
    assert_eq!(e.channel, 0);
    assert_eq!(g.in_flight(), 0);
    assert_eq!(g.stats().tx_sent, 1);
    assert_eq!(g.stats().stale_events, 1);
}

#[test]
fn echoes_go_in_transmit_order() {
    let mut g = started(false);
    let mut markers = Vec::new();
    for id in 0..ECHO_SLOTS as u32 {
        let HostOut::Transmit { marker, .. } =
            g.host_frame(&host(id, std_frame(id)), 0, g.session())
        else {
            panic!()
        };
        markers.push(marker);
    }
    // An eleventh with a busy id is dropped, not echoed.
    assert_eq!(
        g.host_frame(&host(4, std_frame(4)), 0, g.session()),
        HostOut::Dropped(DropReason::SlotBusy)
    );
    for m in markers.iter().rev() {
        g.tx_done(*m, 0);
    }
    let ids: Vec<u32> = drain(&mut g).iter().map(|(f, _)| f.echo_id).collect();
    assert_eq!(ids, (0..10u32).rev().collect::<Vec<_>>());
}

#[test]
fn refused_host_frames_are_echoed_at_once_and_not_sent() {
    let base = host(2, std_frame(0x10));
    let mut cases: Vec<(&str, Vec<u8>)> = Vec::new();
    let mut b = base.clone();
    b[9] = 1;
    cases.push(("channel 1", b));
    let mut b = base.clone();
    b[10] = 1 << 1;
    cases.push(("FD flag", b));
    let mut b = base.clone();
    b[8] = 9;
    cases.push(("dlc 9", b));
    let mut b = base.clone();
    b[4..8].copy_from_slice(&(can_id::ERR | 1).to_le_bytes());
    cases.push(("error flag", b));
    let mut b = base.clone();
    b[4..8].copy_from_slice(&0x800u32.to_le_bytes());
    cases.push(("standard id above 11 bits", b));
    cases.push(("19 bytes", base[..19].to_vec()));
    cases.push(("4 bytes", base[..4].to_vec()));
    let mut long = base.clone();
    long.extend_from_slice(&[0; 5]);
    cases.push(("25 bytes", long));
    for (what, bytes) in cases {
        let mut g = started(true);
        assert_eq!(
            g.host_frame(&bytes, 77, g.session()),
            HostOut::Echoed,
            "{what}"
        );
        assert_eq!(g.queued(), 0, "{what}");
        let f = drain(&mut g);
        assert_eq!(f.len(), 1, "{what}");
        assert_eq!(f[0].0.echo_id, 2, "{what}");
        assert_eq!(f[0].0.channel, 0, "{what}: never a foreign channel");
        assert_eq!(f[0].0.flags, 0, "{what}");
        assert_eq!(f[0].0.timestamp_us, 77, "{what}");
        assert_eq!(g.in_flight(), 0, "{what}");
        assert_eq!(g.stats().refused, 1, "{what}");
    }
    // 24 bytes (a timestamp the kernel never sends) is still a frame.
    let mut g = started(true);
    let mut b = base.clone();
    b.extend_from_slice(&[0; 4]);
    assert!(matches!(
        g.host_frame(&b, 0, g.session()),
        HostOut::Transmit { .. }
    ));
    // An extended id uses all 29 bits.
    let e = host(1, CanFrame::new(0x1fff_ffff, true, false, &[]));
    assert!(matches!(
        g.host_frame(&e, 0, g.session()),
        HostOut::Transmit { .. }
    ));
}

#[test]
fn frames_without_a_usable_echo_id_are_dropped() {
    let mut g = GsUsb::new(cfg(true, true));
    set_timing(&mut g, T_1M);
    assert_eq!(
        g.host_frame(&host(0, std_frame(1)), 0, g.session()),
        HostOut::Dropped(DropReason::Stopped)
    );
    mode(&mut g, 1, 0);
    assert_eq!(
        g.host_frame(&[0, 0, 0], 0, g.session()),
        HostOut::Dropped(DropReason::Short)
    );
    assert_eq!(
        g.host_frame(&host(10, std_frame(1)), 0, g.session()),
        HostOut::Dropped(DropReason::EchoId)
    );
    assert_eq!(
        g.host_frame(&host(ECHO_ID_RX, std_frame(1)), 0, g.session()),
        HostOut::Dropped(DropReason::EchoId)
    );
    assert!(drain(&mut g).is_empty());
    assert_eq!(g.stats().dropped, 4);
}

#[test]
fn echo_data_past_the_dlc_and_of_remote_frames_is_zero() {
    let mut g = started(false);
    let mut b = host(0, std_frame(1));
    b[8] = 2;
    b[12..20].copy_from_slice(&[9; 8]);
    let HostOut::Transmit { frame, marker } = g.host_frame(&b, 0, g.session()) else {
        panic!()
    };
    assert_eq!(frame.data, [9, 9, 0, 0, 0, 0, 0, 0]);
    g.tx_done(marker, 0);
    assert_eq!(drain(&mut g)[0].0.frame.data, [9, 9, 0, 0, 0, 0, 0, 0]);
    let mut r = host(1, CanFrame::new(5, false, true, &[]));
    r[8] = 4;
    r[12..20].copy_from_slice(&[9; 8]);
    let HostOut::Transmit { frame, .. } = g.host_frame(&r, 0, g.session()) else {
        panic!()
    };
    assert_eq!((frame.dlc, frame.data), (4, [0; 8]));
}

#[test]
fn dropped_by_the_controller_means_echoed_now() {
    let mut g = started(true);
    let HostOut::Transmit { marker: m0, .. } = g.host_frame(&host(0, std_frame(0)), 0, g.session())
    else {
        panic!()
    };
    let HostOut::Transmit { marker: m1, .. } = g.host_frame(&host(1, std_frame(1)), 0, g.session())
    else {
        panic!()
    };
    let HostOut::Transmit { .. } = g.host_frame(&host(2, std_frame(2)), 0, g.session()) else {
        panic!()
    };
    assert!(g.tx_unsent(m1, 50));
    g.tx_done(m0, 60);
    // The rest (id 2) dropped by a CCE reset of the controller.
    g.tx_flushed(70);
    assert_eq!(g.queued(), 0);
    let f: Vec<(u32, u32)> = drain(&mut g)
        .iter()
        .map(|(f, _)| (f.echo_id, f.timestamp_us))
        .collect();
    assert_eq!(f, [(1, 50), (0, 60), (2, 70)]);
    assert_eq!(g.stats().unsent, 2);
    assert!(!g.tx_done(m0, 0));
}

#[test]
fn mode_reset_forgets_every_slot_and_nothing_old_is_echoed_after() {
    let mut g = started(true);
    let HostOut::Transmit { marker: queued, .. } =
        g.host_frame(&host(0, std_frame(0)), 0, g.session())
    else {
        panic!()
    };
    let HostOut::Transmit { marker: done, .. } =
        g.host_frame(&host(1, std_frame(1)), 0, g.session())
    else {
        panic!()
    };
    g.tx_done(done, 0);
    // A refused frame whose echo waits for the IN endpoint.
    assert_eq!(
        g.host_frame(&host(2, std_frame(2))[..10], 0, g.session()),
        HostOut::Echoed
    );
    let session = g.session();
    g.bus_status(BusStatus {
        state: BusState::Warning,
        rx_err: 0,
        tx_err: 100,
    });
    g.rx_overflow();
    assert_eq!(mode(&mut g, 0, 0), OutReply::Accepted(Command::Reset));
    assert_eq!(g.in_flight(), 0);
    // Stopped: nothing at all, the RX ring is not even asked.
    let mut buf = [0u8; 64];
    assert_eq!(
        g.next_in(&mut buf, 0, || panic!("rx polled while stopped")),
        None
    );
    // Late TX events from before the reset (stopped or restarted) echo
    // nothing.
    assert!(!g.tx_done(queued, 0));
    assert!(!g.tx_unsent(queued, 0));
    assert_eq!(
        mode(&mut g, 1, 0),
        OutReply::Accepted(Command::Start(g.timing().unwrap()))
    );
    assert!(!g.tx_done(queued, 0), "stale generation");
    assert!(!g.is_session(session), "a frame taken before the reset");
    assert!(g.is_session(g.session()));
    g.tx_flushed(0);
    assert!(
        drain(&mut g).is_empty(),
        "no stale echo, no error frame, no overflow"
    );
    // A new frame reusing id 0 is echoed by its own event only.
    let HostOut::Transmit { marker, .. } = g.host_frame(&host(0, std_frame(9)), 0, g.session())
    else {
        panic!()
    };
    assert_ne!(marker, queued);
    assert!(!g.tx_done(queued, 0));
    assert!(drain(&mut g).is_empty());
    assert!(g.tx_done(marker, 5));
    let f = drain(&mut g);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].0.frame, std_frame(9));
    assert!(f[0].0.flags & FLAG_OVERFLOW == 0);
}

#[test]
fn pending_frames_survive_bus_off_and_are_echoed_when_sent() {
    let mut g = started(true);
    let HostOut::Transmit { marker, .. } = g.host_frame(&host(6, std_frame(6)), 0, g.session())
    else {
        panic!()
    };
    g.bus_status(status(BusState::BusOff, 0, 255));
    g.bus_status(status(BusState::Active, 0, 0));
    assert_eq!(g.queued(), 1);
    let f = drain(&mut g);
    assert!(
        f.iter().all(|(f, _)| f.echo_id == ECHO_ID_RX),
        "only error frames"
    );
    assert!(g.tx_done(marker, 9));
    let f = drain(&mut g);
    assert_eq!((f.len(), f[0].0.echo_id, f[0].0.timestamp_us), (1, 6, 9));
}

/// The session is 4 bits (the FDCAN message marker is 8 and the echo id
/// takes the other four): a TX event held across 1 to 15 MODE starts
/// matches nothing; across 16 the session wraps and it would match. The
/// caller's reset sequence (TX event FIFO and ring emptied) keeps every
/// event inside one session, which is the bound the module docs state.
#[test]
fn session_wraps_after_16_starts_and_not_before() {
    for restarts in 1..=16u32 {
        let mut g = started(false);
        let HostOut::Transmit { marker: old, .. } =
            g.host_frame(&host(0, std_frame(0x10)), 0, g.session())
        else {
            panic!()
        };
        for _ in 0..restarts {
            mode(&mut g, 0, 0);
            mode(&mut g, 1, 0);
        }
        let HostOut::Transmit { marker: new, .. } =
            g.host_frame(&host(0, std_frame(0x20)), 0, g.session())
        else {
            panic!()
        };
        if restarts < 16 {
            assert_ne!(old, new, "{restarts}");
            assert!(!g.tx_done(old, 1), "{restarts}: stale event matched");
            assert!(g.tx_done(new, 2), "{restarts}");
        } else {
            assert_eq!(old, new, "the 4-bit session wraps at 16");
            assert!(g.tx_done(old, 1), "the documented limit");
        }
    }
}

/// An OUT packet read before a MODE reset and handled after the next MODE
/// start (review experiment e2) is dropped without an echo, and the
/// kernel's own frame with that echo id in the new session goes out.
#[test]
fn a_packet_read_in_an_earlier_session_is_dropped() {
    let mut g = started(false);
    let read_in = g.session();
    let stale = host(3, std_frame(0x33));
    mode(&mut g, 0, 0);
    mode(&mut g, 1, 0);
    assert_eq!(
        g.host_frame(&stale, 0, read_in),
        HostOut::Dropped(DropReason::OldSession)
    );
    assert_eq!(g.stats().dropped, 1);
    assert_eq!(g.in_flight(), 0);
    let HostOut::Transmit { frame, marker } =
        g.host_frame(&host(3, std_frame(0x44)), 0, g.session())
    else {
        panic!()
    };
    assert_eq!(frame.id(), 0x44);
    assert!(g.tx_done(marker, 5));
    let f = drain(&mut g);
    assert_eq!(f.len(), 1);
    assert_eq!((f[0].0.echo_id, f[0].0.frame.id()), (3, 0x44));
    // Read while stopped, handled after the start: dropped too.
    mode(&mut g, 0, 0);
    let read_stopped = g.session();
    mode(&mut g, 1, 0);
    assert_eq!(
        g.host_frame(&host(1, std_frame(1)), 0, read_stopped),
        HostOut::Dropped(DropReason::OldSession)
    );
    // Read while stopped, handled while stopped.
    mode(&mut g, 0, 0);
    assert_eq!(
        g.host_frame(&host(1, std_frame(1)), 0, g.session()),
        HostOut::Dropped(DropReason::Stopped)
    );
    assert!(drain(&mut g).is_empty());
}

/// The controller did not start: `start_failed` returns to stopped,
/// nothing accepted in between is echoed, the next MODE start works.
#[test]
fn a_failed_hardware_start_leaves_the_channel_stopped() {
    let mut g = GsUsb::new(cfg(true, true));
    set_timing(&mut g, T_1M);
    assert!(matches!(
        mode(&mut g, 1, feature::HW_TIMESTAMP),
        OutReply::Accepted(Command::Start(_))
    ));
    let failed = g.session();
    // A frame slipped in before the caller saw the failure.
    let HostOut::Transmit { marker, .. } = g.host_frame(&host(0, std_frame(1)), 0, failed) else {
        panic!()
    };
    g.start_failed();
    assert!(!g.is_started());
    assert_eq!(g.in_flight(), 0);
    assert!(drain(&mut g).is_empty());
    assert_eq!(
        g.host_frame(&host(0, std_frame(1)), 0, g.session()),
        HostOut::Dropped(DropReason::Stopped)
    );
    let mut buf = [0u8; 64];
    assert_eq!(
        g.control_in(ctl(request::GET_STATE, 0, 0, 12), &mut buf, 0),
        InReply::Data(12)
    );
    assert_eq!(&buf[..12], words(&[4, 0, 0]).as_slice(), "STOPPED");
    // Calling it again, or while stopped, changes nothing.
    g.start_failed();
    assert!(!g.is_started());
    // The next start works and the failed session's event matches nothing.
    assert!(matches!(
        mode(&mut g, 1, 0),
        OutReply::Accepted(Command::Start(_))
    ));
    assert_ne!(g.session(), failed);
    assert!(!g.tx_done(marker, 0));
    assert_eq!(g.frame_len(), FRAME_LEN);
    let HostOut::Transmit { marker, .. } = g.host_frame(&host(0, std_frame(2)), 0, g.session())
    else {
        panic!()
    };
    assert!(g.tx_done(marker, 3));
    assert_eq!(drain(&mut g).len(), 1);
}

/// Small deterministic generator for the invariant test.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, n: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % u64::from(n)) as u32
    }
}

/// The kernel's side of the echo protocol: ten slots, an id is reused only
/// after its echo, every slot freed at interface down. Random traffic,
/// refusals, controller drops, flushes, stale events and resets; checks
/// that no echo arrives for an id the kernel does not hold, none twice,
/// and that once the controller has reported every frame, every id the
/// kernel holds has been echoed (no slot leaks).
#[test]
fn every_accepted_frame_is_echoed_exactly_once_under_random_traffic() {
    // (echoes, refused, unsent, resets, stale events tried) over all seeds.
    let mut seen = [0u32; 5];
    for seed in 0..200u64 {
        let mut rng = Lcg(seed);
        let hw_ts = seed % 2 == 0;
        let mut g = started(hw_ts);
        let mut kernel = [false; ECHO_SLOTS]; // id outstanding
        let mut fifo: Vec<u8> = Vec::new(); // markers in the TX FIFO
        let mut stale: Vec<u8> = Vec::new(); // markers from old sessions
        let mut buf = [0u8; 64];
        for _ in 0..400 {
            match rng.next(10) {
                0..=2 => {
                    // The kernel sends with its lowest free id.
                    if let Some(id) = kernel.iter().position(|b| !b) {
                        let mut b = host(id as u32, std_frame(rng.next(0x800)));
                        if rng.next(6) == 0 {
                            b[9] = 1; // refused
                        }
                        match g.host_frame(&b, 0, g.session()) {
                            HostOut::Transmit { marker, .. } => fifo.push(marker),
                            HostOut::Echoed => seen[1] += 1,
                            HostOut::Dropped(r) => panic!("seed {seed}: dropped {r:?}"),
                        }
                        kernel[id] = true;
                    }
                }
                3 | 4 => {
                    if !fifo.is_empty() {
                        let m = fifo.remove(0);
                        if rng.next(8) == 0 {
                            assert!(g.tx_unsent(m, 0), "seed {seed}");
                            seen[2] += 1;
                        } else {
                            assert!(g.tx_done(m, 0), "seed {seed}");
                        }
                    }
                }
                5 => {
                    if let Some(m) = stale.get(rng.next(stale.len().max(1) as u32) as usize) {
                        assert!(!g.tx_done(*m, 0), "seed {seed}: stale event matched");
                        seen[4] += 1;
                    }
                }
                6 => {
                    if rng.next(4) == 0 {
                        g.tx_flushed(0);
                        fifo.clear();
                    }
                }
                7 => {
                    if rng.next(10) == 0 {
                        // Interface down and up: the kernel frees all.
                        stale.append(&mut fifo);
                        mode(&mut g, 0, 0);
                        kernel = [false; ECHO_SLOTS];
                        seen[3] += 1;
                        mode(&mut g, 1, if hw_ts { feature::HW_TIMESTAMP } else { 0 });
                    }
                }
                _ => {
                    let ts = rng.next(1000);
                    if let Some(n) = g.next_in(&mut buf, 0, || Some((std_frame(1), ts))) {
                        assert_eq!(n, g.frame_len());
                        let f = HostFrame::decode(&buf[..n]).unwrap();
                        assert_eq!(f.channel, 0);
                        if f.echo_id != ECHO_ID_RX {
                            let id = f.echo_id as usize;
                            assert!(kernel[id], "seed {seed}: echo for free id {id}");
                            seen[0] += 1;
                            kernel[id] = false;
                        }
                    }
                }
            }
            assert_eq!(
                g.in_flight(),
                kernel.iter().filter(|b| **b).count(),
                "seed {seed}"
            );
        }
        // The controller reports every frame; then nothing is held.
        for m in fifo.drain(..) {
            assert!(g.tx_done(m, 0));
        }
        while g.next_in(&mut buf, 0, || None).is_some() {
            let f = HostFrame::decode(&buf[..g.frame_len()]).unwrap();
            if f.echo_id != ECHO_ID_RX {
                assert!(kernel[f.echo_id as usize]);
                kernel[f.echo_id as usize] = false;
            }
        }
        assert_eq!(kernel, [false; ECHO_SLOTS], "seed {seed}: leaked slot");
        assert_eq!(g.in_flight(), 0);
    }
    assert!(
        seen.iter().all(|n| *n > 50),
        "every case exercised: {seen:?}"
    );
}

// ---- error frames, state, overflow ---------------------------------------

fn status(state: BusState, rx_err: u8, tx_err: u8) -> BusStatus {
    BusStatus {
        state,
        rx_err,
        tx_err,
    }
}

#[test]
fn state_changes_become_error_frames() {
    let mut g = started(true);
    g.bus_status(status(BusState::Active, 5, 5));
    assert!(drain(&mut g).is_empty(), "no change, no frame");
    g.bus_status(status(BusState::Warning, 0, 100));
    g.bus_status(status(BusState::Warning, 0, 110)); // counters only
    g.bus_status(status(BusState::Passive, 130, 0));
    g.bus_status(status(BusState::BusOff, 0, 255));
    g.bus_status(status(BusState::Active, 0, 0));
    let f: Vec<CanFrame> = drain(&mut g).iter().map(|(f, _)| f.frame).collect();
    let id = |class| can_id::ERR | err::CNT | class;
    assert_eq!(
        f,
        [
            CanFrame {
                can_id: id(err::CRTL),
                dlc: 8,
                data: [0, err::CRTL_TX_WARNING, 0, 0, 0, 0, 100, 0]
            },
            CanFrame {
                can_id: id(err::CRTL),
                dlc: 8,
                data: [0, err::CRTL_RX_PASSIVE, 0, 0, 0, 0, 0, 130]
            },
            CanFrame {
                can_id: id(err::BUSOFF),
                dlc: 8,
                data: [0, 0, 0, 0, 0, 0, 255, 0]
            },
        ][..]
            .iter()
            .copied()
            .chain([CanFrame {
                can_id: id(err::RESTARTED),
                dlc: 8,
                data: [0; 8]
            }])
            .collect::<Vec<_>>()
    );
    assert_eq!(g.stats().error_frames, 4);
    // Back down from warning: CRTL active.
    g.bus_status(status(BusState::Warning, 96, 96));
    g.bus_status(status(BusState::Active, 0, 0));
    let f: Vec<CanFrame> = drain(&mut g).iter().map(|(f, _)| f.frame).collect();
    assert_eq!(f[0].data[1], err::CRTL_TX_WARNING | err::CRTL_RX_WARNING);
    assert_eq!(f[1].can_id, id(err::CRTL));
    assert_eq!(f[1].data[1], err::CRTL_ACTIVE);
    // Flag without a counter at the level: both directions.
    g.bus_status(status(BusState::Passive, 0, 0));
    let f = drain(&mut g);
    assert_eq!(
        f[0].0.frame.data[1],
        err::CRTL_TX_PASSIVE | err::CRTL_RX_PASSIVE
    );
    // Bus off straight to warning: restarted, then the warning.
    g.bus_status(status(BusState::BusOff, 0, 255));
    g.bus_status(status(BusState::Warning, 0, 97));
    let f: Vec<u32> = drain(&mut g).iter().map(|(f, _)| f.frame.can_id).collect();
    assert_eq!(f, [id(err::BUSOFF), id(err::RESTARTED), id(err::CRTL)]);
}

#[test]
fn error_frames_are_rx_frames_on_channel_0() {
    let mut g = started(true);
    g.bus_status(status(BusState::BusOff, 0, 255));
    let mut buf = [0u8; 64];
    let n = g.next_in(&mut buf, 999, || None).unwrap();
    let f = HostFrame::decode(&buf[..n]).unwrap();
    assert_eq!((f.echo_id, f.channel, f.timestamp_us), (ECHO_ID_RX, 0, 999));
}

#[test]
fn error_queue_keeps_the_latest() {
    let mut g = started(false);
    for i in 0..10u8 {
        let s = if i % 2 == 0 {
            BusState::Warning
        } else {
            BusState::Active
        };
        g.bus_status(status(s, 0, 100 + i));
    }
    let f = drain(&mut g);
    assert_eq!(f.len(), ERROR_QUEUE);
    assert_eq!(g.stats().error_frames_lost, 6);
    assert_eq!(f.last().unwrap().0.frame.data[1], err::CRTL_ACTIVE);
}

#[test]
fn no_error_frames_while_stopped_and_state_restarts_active() {
    let mut g = GsUsb::new(cfg(true, true));
    set_timing(&mut g, T_1M);
    g.bus_status(status(BusState::BusOff, 0, 255));
    mode(&mut g, 1, 0);
    assert!(drain(&mut g).is_empty());
    let mut buf = [0u8; 64];
    let st = ctl(request::GET_STATE, 0, 0, 12);
    assert_eq!(g.control_in(st, &mut buf, 0), InReply::Data(12));
    assert_eq!(&buf[..12], words(&[0, 0, 0]).as_slice());
    g.bus_status(status(BusState::Passive, 3, 140));
    g.control_in(st, &mut buf, 0);
    assert_eq!(&buf[..12], words(&[2, 3, 140]).as_slice());
    mode(&mut g, 0, 0);
    g.control_in(st, &mut buf, 0);
    assert_eq!(&buf[..12], words(&[4, 3, 140]).as_slice());
}

#[test]
fn overflow_flag_rides_on_the_next_frame_once() {
    let mut g = started(true);
    g.rx_overflow();
    let mut buf = [0u8; 64];
    let n = g.next_in(&mut buf, 0, || Some((std_frame(1), 0))).unwrap();
    assert_eq!(HostFrame::decode(&buf[..n]).unwrap().flags, FLAG_OVERFLOW);
    let n = g.next_in(&mut buf, 0, || Some((std_frame(1), 0))).unwrap();
    assert_eq!(HostFrame::decode(&buf[..n]).unwrap().flags, 0);
    // On an echo too.
    g.rx_overflow();
    let HostOut::Transmit { marker, .. } = g.host_frame(&host(0, std_frame(0)), 0, g.session())
    else {
        panic!()
    };
    g.tx_done(marker, 0);
    let f = drain(&mut g);
    assert_eq!((f[0].0.echo_id, f[0].0.flags), (0, FLAG_OVERFLOW));
    // Not while stopped, and none carried into the next session.
    mode(&mut g, 0, 0);
    g.rx_overflow();
    mode(&mut g, 1, feature::HW_TIMESTAMP);
    let n = g.next_in(&mut buf, 0, || Some((std_frame(1), 0))).unwrap();
    assert_eq!(HostFrame::decode(&buf[..n]).unwrap().flags, 0);
    assert_eq!(g.stats().rx_overflows, 3);
}

#[test]
fn echoes_then_errors_then_received_frames() {
    let mut g = started(true);
    let HostOut::Transmit { marker, .. } = g.host_frame(&host(5, std_frame(0)), 0, g.session())
    else {
        panic!()
    };
    g.tx_done(marker, 0);
    g.bus_status(status(BusState::Warning, 0, 100));
    let mut buf = [0u8; 64];
    let mut polled = 0;
    let mut kinds = Vec::new();
    for _ in 0..3 {
        let n = g
            .next_in(&mut buf, 0, || {
                polled += 1;
                Some((std_frame(0x42), 1))
            })
            .unwrap();
        let f = HostFrame::decode(&buf[..n]).unwrap();
        kinds.push((f.echo_id, f.frame.can_id & can_id::ERR != 0));
    }
    assert_eq!(kinds, [(5, false), (ECHO_ID_RX, true), (ECHO_ID_RX, false)]);
    assert_eq!(polled, 1, "the ring is read only when nothing else waits");
    assert_eq!(g.stats().rx, 1);
}

// ---- arbitrary input -------------------------------------------------------

/// A full 32-bit value from the generator (its `next` gives 31 bits).
fn any32(r: &mut Lcg) -> u32 {
    (r.next(1 << 16) << 16) | r.next(1 << 16)
}

fn any_bytes(r: &mut Lcg, max: u32) -> Vec<u8> {
    let len = r.next(max + 1);
    (0..len).map(|_| r.next(256) as u8).collect()
}

/// "No panics on any input" (the crate's `no_std` device rule): arbitrary
/// control requests (any request, wValue, wIndex, wLength, data), timings,
/// MODE flags, packets of any length and mutated frames, current, stale
/// and random sessions and markers, flushes, overflows, bus states,
/// lockout, failed starts, IN buffers of any size, and hostile limits.
/// Checked on the way: in-flight bounded, every IN transfer is
/// `frame_len()` bytes on channel 0, no echo for an id not outstanding,
/// every stored timing inside the FDCAN's range. Overflow checks are on
/// in the test profile, so a wrapping slip panics here.
#[test]
fn arbitrary_input_never_panics_and_keeps_the_invariants() {
    // (transmitted, refused, old session, echoes delivered, starts).
    let mut seen = [0u32; 5];
    for seed in 0..100u64 {
        let mut r = Lcg(seed.wrapping_mul(7919).wrapping_add(1));
        let limits = if r.next(4) == 0 {
            Limits {
                fclk_can: any32(&mut r),
                tseg1_min: any32(&mut r),
                tseg1_max: any32(&mut r),
                tseg2_min: any32(&mut r),
                tseg2_max: any32(&mut r),
                sjw_max: any32(&mut r),
                brp_min: any32(&mut r),
                brp_max: any32(&mut r),
                brp_inc: any32(&mut r),
            }
        } else {
            Limits::fdcan(FCLK)
        };
        let mut g = GsUsb::new(Config {
            interface: r.next(3) as u8,
            limits,
            ..cfg(r.next(2) == 0, r.next(2) == 0)
        });
        let mut outstanding = [false; ECHO_SLOTS];
        let mut markers: Vec<u8> = Vec::new();
        let mut sessions: Vec<u8> = Vec::new();
        for _ in 0..2000 {
            match r.next(13) {
                0 => {
                    let c = ctl(
                        r.next(20) as u8,
                        r.next(3) as u16,
                        r.next(3) as u16,
                        r.next(1 << 16) as u16,
                    );
                    let d = any_bytes(&mut r, 40);
                    if let OutReply::Accepted(Command::Reset) = g.control_out(c, &d) {
                        outstanding = [false; ECHO_SLOTS];
                    }
                }
                1 => {
                    if r.next(2) == 0 {
                        let w: Vec<u32> = if r.next(3) == 0 {
                            T_1M.to_vec()
                        } else {
                            (0..5)
                                .map(|_| {
                                    if r.next(2) == 0 {
                                        r.next(80)
                                    } else {
                                        any32(&mut r)
                                    }
                                })
                                .collect()
                        };
                        g.control_out(ctl(request::BITTIMING, 0, 0, 20), &words(&w));
                    } else {
                        let m = r.next(3);
                        let f = match r.next(3) {
                            0 => 0,
                            1 => feature::HW_TIMESTAMP,
                            _ => any32(&mut r),
                        };
                        sessions.push(g.session());
                        match mode(&mut g, m, f) {
                            OutReply::Accepted(Command::Reset) => outstanding = [false; ECHO_SLOTS],
                            OutReply::Accepted(Command::Start(_)) => seen[4] += 1,
                            _ => {}
                        }
                    }
                }
                2 => {
                    let c = ctl(
                        r.next(20) as u8,
                        r.next(3) as u16,
                        r.next(3) as u16,
                        r.next(1 << 16) as u16,
                    );
                    let mut buf = std::vec![0u8; r.next(64) as usize];
                    if let InReply::Data(n) = g.control_in(c, &mut buf, any32(&mut r)) {
                        assert!(n <= buf.len() && n <= usize::from(c.length));
                    }
                }
                3 | 4 => {
                    let mut b = if r.next(3) == 0 {
                        any_bytes(&mut r, 70)
                    } else {
                        let id = r.next(12);
                        let f = if r.next(2) == 0 {
                            std_frame(r.next(0x800))
                        } else {
                            CanFrame {
                                can_id: any32(&mut r),
                                dlc: r.next(10) as u8,
                                data: [r.next(256) as u8; 8],
                            }
                        };
                        host(id, f)
                    };
                    if r.next(4) == 0 && b.len() >= FRAME_LEN {
                        b[8] = r.next(256) as u8;
                        b[9] = r.next(2) as u8;
                        b[10] = r.next(2) as u8;
                    }
                    let session = match r.next(6) {
                        0 => r.next(256) as u8,
                        1 => sessions.last().copied().unwrap_or(0),
                        _ => g.session(),
                    };
                    let id = b
                        .get(..4)
                        .map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]));
                    match g.host_frame(&b, any32(&mut r), session) {
                        HostOut::Transmit { marker, frame } => {
                            assert!(frame.dlc <= 8);
                            assert_eq!(marker >> 4, g.session());
                            markers.push(marker);
                            outstanding[id.unwrap() as usize] = true;
                            seen[0] += 1;
                        }
                        HostOut::Echoed => {
                            outstanding[id.unwrap() as usize] = true;
                            seen[1] += 1;
                        }
                        HostOut::Dropped(DropReason::OldSession) => seen[2] += 1,
                        HostOut::Dropped(_) => {}
                    }
                }
                5 => {
                    let m = if !markers.is_empty() && r.next(2) == 0 {
                        markers.remove(r.next(markers.len() as u32) as usize)
                    } else {
                        r.next(256) as u8
                    };
                    if r.next(3) == 0 {
                        g.tx_unsent(m, 0);
                    } else {
                        g.tx_done(m, any32(&mut r));
                    }
                }
                6 => g.tx_flushed(0),
                7 => g.rx_overflow(),
                8 => {
                    let st = [
                        BusState::Active,
                        BusState::Warning,
                        BusState::Passive,
                        BusState::BusOff,
                    ][r.next(4) as usize];
                    g.bus_status(status(st, r.next(256) as u8, r.next(256) as u8));
                }
                9 => g.set_lockout(r.next(2) == 0),
                10 => {
                    if r.next(8) == 0 {
                        g.start_failed();
                        outstanding = [false; ECHO_SLOTS];
                    }
                }
                _ => {
                    let mut buf = std::vec![0u8; r.next(40) as usize];
                    let rxf = CanFrame {
                        can_id: any32(&mut r),
                        dlc: r.next(256) as u8,
                        data: [r.next(256) as u8; 8],
                    };
                    let give = r.next(2) == 0;
                    let ts = any32(&mut r);
                    let got = g.next_in(&mut buf, 0, || give.then_some((rxf, ts)));
                    if let Some(n) = got {
                        assert_eq!(n, g.frame_len());
                        let f = HostFrame::decode(&buf[..n]).unwrap();
                        assert_eq!(f.channel, 0);
                        if f.echo_id != ECHO_ID_RX {
                            let id = f.echo_id as usize;
                            assert!(id < ECHO_SLOTS);
                            assert!(outstanding[id], "seed {seed}: echo of id {id}");
                            outstanding[id] = false;
                            seen[3] += 1;
                        }
                    }
                }
            }
            assert!(g.in_flight() <= ECHO_SLOTS);
            assert!(g.queued() <= g.in_flight());
            assert!(g.session() < 16);
            if let Some(t) = g.timing() {
                assert!(
                    (hw::QUANTA_MIN..=hw::QUANTA_MAX).contains(&t.quanta()),
                    "seed {seed}: {t:?}"
                );
                assert!(t.sjw >= 1 && t.sjw <= t.seg2, "seed {seed}: {t:?}");
                assert!((1..=512).contains(&t.prescaler));
            }
        }
    }
    assert!(
        seen.iter().all(|n| *n > 100),
        "every path exercised: {seen:?}"
    );
}
