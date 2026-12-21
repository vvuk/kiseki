// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The UART host link's build-time facts (used by `kiseki-fw-stm32`'s
//! `build.rs`): which USARTs can carry it on a chip family, with their DMA
//! streams, interrupt lines and kernel clock, and the baud rate check.
//!
//! **Baud rate.** The USART divides its kernel clock (the APB clock) by
//! BRR, a 12.4 fixed-point USARTDIV with 16x oversampling: the bit time
//! is `BRR / f_ck`, so the rate the USART really runs is
//! `f_ck / BRR` with `BRR = round(f_ck / baud)` (RM0090 Rev 23, USART
//! "Fractional baud rate generation"; embassy-stm32 0.6.0
//! `usart::find_and_set_brr` computes it this way). [`check_baud`] gives
//! that rate and its error and refuses a rate off by more than
//! [`MAX_BAUD_ERROR_PPM`]: a 16x-oversampling receiver tolerates about
//! 3.75 % of total mismatch between the two ends (RM0090, "USART receiver
//! tolerance to clock deviation"), and the host's side has its own error;
//! 1 % for the device leaves the rest to the host and the crystals.

/// Largest error of the device's real baud rate against the configured
/// one, parts per million (1 %).
pub const MAX_BAUD_ERROR_PPM: u32 = 10_000;

/// Lowest baud rate the link is built for (the printer config's lowest
/// `baud=`, `kiseki_board::build_options::UART_BAUD_MIN`): the largest
/// request and its reply take a quarter of the host's request timeout on
/// the wire at most ([`fits_request_timeout`]).
pub const MIN_BAUD: u32 = 57_600;

/// Whether a request frame of `request` bytes and its reply frame of
/// `reply` bytes take at most a quarter of `timeout_ms` on the wire at
/// `baud` (10 bits per byte): the rest of the timeout is left for the
/// device's work, the host's scheduling and traffic queued ahead.
pub const fn fits_request_timeout(
    baud: u32,
    request: usize,
    reply: usize,
    timeout_ms: u32,
) -> bool {
    let bytes = request.saturating_add(reply) as u64;
    // bytes x 10 bits / baud <= timeout / 4, in integers.
    bytes
        .saturating_mul(10)
        .saturating_mul(1000)
        .saturating_mul(4)
        <= (timeout_ms as u64).saturating_mul(baud as u64)
}

/// Smallest BRR the USART takes with 16x oversampling (RM0090: USARTDIV
/// below 1 is not allowed; embassy-stm32 then switches to 8x oversampling,
/// which this link does not use).
pub const MIN_BRR: u32 = 16;

/// The baud rate the USART really runs at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Baud {
    /// BRR (16 x USARTDIV).
    pub brr: u32,
    /// The real rate, `f_ck / BRR`, rounded down.
    pub actual: u32,
    /// `|actual - wanted| / wanted`, parts per million, rounded up.
    pub error_ppm: u32,
}

/// Why a baud rate cannot be built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BaudError {
    /// Below [`MIN_BAUD`].
    TooLow,
    /// The kernel clock is too slow for it with 16x oversampling
    /// (BRR below [`MIN_BRR`]).
    TooHigh,
    /// The nearest BRR misses by more than [`MAX_BAUD_ERROR_PPM`] (the
    /// error it would have).
    Inexact(u32),
}

/// The USART's real rate for `baud` from a kernel clock of `kernel_hz`.
pub fn check_baud(kernel_hz: u32, baud: u32) -> Result<Baud, BaudError> {
    if baud < MIN_BAUD {
        return Err(BaudError::TooLow);
    }
    let k = u64::from(kernel_hz);
    let b = u64::from(baud);
    // `b` is at least MIN_BAUD here: no division by zero; u64 holds every
    // product below (32 x 32 bits, then x 10^6 of a difference below 2^32).
    let brr = k.saturating_add(b / 2).checked_div(b).unwrap_or(0);
    if brr > 0xFFFF {
        return Err(BaudError::TooLow);
    }
    if brr < u64::from(MIN_BRR) {
        return Err(BaudError::TooHigh);
    }
    // The real rate times BRR is the kernel clock exactly: compare
    // `k` with `baud x brr` to keep the error exact.
    let nominal = b.saturating_mul(brr);
    let diff = k.abs_diff(nominal);
    let error_ppm = diff.saturating_mul(1_000_000).div_ceil(nominal.max(1));
    let error_ppm = u32::try_from(error_ppm).unwrap_or(u32::MAX);
    let baud_out = Baud {
        brr: u32::try_from(brr).unwrap_or(u32::MAX),
        actual: u32::try_from(k.checked_div(brr).unwrap_or(0)).unwrap_or(u32::MAX),
        error_ppm,
    };
    if error_ppm > MAX_BAUD_ERROR_PPM {
        return Err(BaudError::Inexact(error_ppm));
    }
    Ok(baud_out)
}

/// The USART and DMA of a UART link on one chip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UartLinkHw {
    /// USART instance (`"USART1"`, embassy's name).
    pub periph: &'static str,
    /// Its interrupt line.
    pub irq: &'static str,
    /// Transmit DMA channel (embassy's name, `"DMA2_CH7"`) and its
    /// interrupt line.
    pub tx_dma: (&'static str, &'static str),
    /// Receive DMA channel and its interrupt line.
    pub rx_dma: (&'static str, &'static str),
    /// The receive stream as (DMA controller 1 or 2, stream 0..=7): the
    /// receiver programs it by register (`uart_rx`).
    pub rx_stream: (u8, u8),
    /// Kernel clock of the USART (its APB clock), Hz.
    pub kernel_hz: u32,
}

/// APB1 clock of the F4 tree (`crate::f4_clock`, which `chip/f4.rs`
/// builds the tree from).
pub const F4_APB1_HZ: u32 = crate::f4_clock::APB1_HZ;
/// APB2 clock of the F4 tree.
pub const F4_APB2_HZ: u32 = crate::f4_clock::APB2_HZ;

/// The UART link's hardware on the STM32F4 family (the GD32F425 with the
/// STM32F407's names): USART1, USART2, USART3 and USART6.
///
/// DMA streams from RM0090 Rev 23, Tables 43 and 44 ("DMA1/DMA2 request
/// mapping"), as stm32-metapac 21.0.0 encodes them for the STM32F407
/// (embassy-stm32 checks the pairing at compile time). Where a USART has
/// two receive streams the one not wanted by the driver lines' timers
/// (`socket_bus_f4.rs`: TIM1_UP is DMA2 stream 5, TIM8_UP DMA2 stream 1) is taken:
/// USART1 and USART6 receive on DMA2 stream 2. The GD32F425 has the same
/// requests on the same channels and sub-peripherals (GD32F4xx User Manual
/// Rev 2.8, Table 10-2 for DMA0 and Table 10-3 for DMA1, its USART0,
/// USART1, USART2 and USART5 being ST's USART1, USART2, USART3 and USART6).
pub fn stm32f4_uart_link(periph: &str) -> Option<UartLinkHw> {
    let hw = |periph, tx: (_, _), rx: (&'static str, _), kernel_hz| UartLinkHw {
        periph,
        irq: periph,
        tx_dma: tx,
        rx_dma: rx,
        rx_stream: dma_stream(rx.0).unwrap_or((0, 0)),
        kernel_hz,
    };
    Some(match periph {
        "USART1" => hw(
            "USART1",
            ("DMA2_CH7", "DMA2_STREAM7"),
            ("DMA2_CH2", "DMA2_STREAM2"),
            F4_APB2_HZ,
        ),
        "USART2" => hw(
            "USART2",
            ("DMA1_CH6", "DMA1_STREAM6"),
            ("DMA1_CH5", "DMA1_STREAM5"),
            F4_APB1_HZ,
        ),
        "USART3" => hw(
            "USART3",
            ("DMA1_CH3", "DMA1_STREAM3"),
            ("DMA1_CH1", "DMA1_STREAM1"),
            F4_APB1_HZ,
        ),
        "USART6" => hw(
            "USART6",
            ("DMA2_CH6", "DMA2_STREAM6"),
            ("DMA2_CH2", "DMA2_STREAM2"),
            F4_APB2_HZ,
        ),
        _ => return None,
    })
}

/// `(controller, stream)` of an embassy DMA channel name (`"DMA2_CH2"`).
pub fn dma_stream(name: &str) -> Option<(u8, u8)> {
    let (dma, ch) = name.strip_prefix("DMA")?.split_once("_CH")?;
    let (dma, ch) = (dma.parse::<u8>().ok()?, ch.parse::<u8>().ok()?);
    ((1..=2).contains(&dma) && ch <= 7).then_some((dma, ch))
}

/// Bytes the device's receive ring holds (`kiseki-fw-stm32/src/
/// uart_link.rs`, `crate::uart_rx`): 32 KiB of main SRAM. There is no flow
/// control, so the ring must hold everything the host can have sent and
/// the device not yet read. The device reads a request only once it has
/// room for the reply, so unread bytes are requests (and topics) the host
/// sent and has no answer to. The host has two kinds of segment senders:
/// - the queue runner keeps at most `kiseki_proto::MAX_REQUESTS_IN_FLIGHT`
///   (128) tracked requests per device outstanding;
/// - a triggered move's streams (homing, probing, `kiseki_host::motion`)
///   keep at most the device's queue depth ([`STM32_QUEUE_DEPTH`], 127) per
///   motor outstanding, for every motor of the device at once (at most
///   [`RING_MOTORS`]).
///
/// Each is a segment enqueue of at most 45 bytes framed (every term at its
/// widest; about 17 for a typical segment), plus the untracked traffic
/// ([`UNTRACKED_ALLOWANCE`]). [`ring_bound`] of the larger: 4 x 127 x 45 +
/// 1031 = 23 891 bytes; the test checks the ring covers it and that the
/// receiver loses nothing when all of it arrives unread.
pub const RX_RING: usize = 32768;

/// The STM32 firmware's per-motor segment queue depth
/// (`kiseki-fw-stm32/src/motion.rs` `QUEUE_DEPTH`, which asserts it is
/// this; the UART link is built on the F4 family only, whose depth is
/// 127).
pub const STM32_QUEUE_DEPTH: usize = 127;

/// Most motors of a board with a UART link the ring is sized for (the
/// SV06 ACE main board drives four; `kiseki-fw-stm32/src/uart_link.rs`
/// refuses to build a UART link on a board with more).
pub const RING_MOTORS: usize = 4;

/// Framed size of the largest request a device on this link takes (a
/// 512-byte message, `uart_link::MAX_MESSAGE`; checked against
/// `kiseki_link::cobs::max_frame_len` in the tests).
pub const MAX_REQUEST_FRAME: usize = 519;

/// Bytes of untracked traffic that can wait in the ring beside the tracked
/// requests: one synchronous request of the largest size in flight (the
/// machine serialises them per device; the clock exchange is one, a few
/// bytes) and 512 bytes of topics, the most frequent being the relayed
/// group alives (about 10 bytes every 10 ms during a triggered move) and
/// the host alive (every 250 ms): half a second of them. A receive task
/// stalled that long has already cost the host's requests their 500 ms
/// timeout.
pub const UNTRACKED_ALLOWANCE: usize = MAX_REQUEST_FRAME + 512;

/// Most framed bytes the host can have sent to a UART device without a
/// reply: `in_flight` requests of `frame` bytes plus
/// [`UNTRACKED_ALLOWANCE`].
pub const fn ring_bound(in_flight: usize, frame: usize) -> usize {
    in_flight
        .saturating_mul(frame)
        .saturating_add(UNTRACKED_ALLOWANCE)
}

/// Framed size of the largest segment enqueue (`kiseki/motion/enq`): the
/// duration and all three terms at their widest varint encoding.
#[cfg(test)]
fn max_enqueue_frame() -> usize {
    use kiseki_proto::EndpointId as _;
    let worst = kiseki_proto::EnqueueSegment {
        motor: u8::MAX,
        seq: u8::MAX,
        segment: kiseki_proto::WireSegment {
            duration: u32::MAX,
            d1: i64::MIN,
            d2: i64::MIN,
            d3: i64::MIN,
        },
    };
    let mut buf = [0u8; 96];
    let n = kiseki_proto::encode(&mut buf, kiseki_proto::EnqueueEnd::REQ_ID, u8::MAX, &worst)
        .unwrap_or(buf.len());
    kiseki_link::cobs::max_frame_len(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;

    #[test]
    fn exact_rates_from_the_f4_apb2() {
        for baud in [
            115_200, 250_000, 500_000, 1_000_000, 1_500_000, 2_000_000, 3_000_000, 4_500_000,
        ] {
            let b = check_baud(F4_APB2_HZ, baud).unwrap();
            assert_eq!(b.error_ppm, 0, "{baud}");
            assert_eq!(b.actual, baud);
        }
        assert_eq!(check_baud(F4_APB2_HZ, 250_000).unwrap().brr, 288);
    }

    #[test]
    fn near_rates_carry_their_error() {
        // 72 MHz / 230 400 = 312.5: BRR 313 (round half up), 0.16 % slow.
        let b = check_baud(F4_APB2_HZ, 230_400).unwrap();
        assert_eq!(b.brr, 313);
        assert_eq!(b.error_ppm, 1598);
        // 36 MHz / 921 600 = 39.06: BRR 39, 0.16 % fast.
        let b = check_baud(F4_APB1_HZ, 921_600).unwrap();
        assert_eq!(b.brr, 39);
        assert!(b.error_ppm > 1000 && b.error_ppm < 2000, "{b:?}");
    }

    #[test]
    fn refusals() {
        assert_eq!(check_baud(F4_APB2_HZ, MIN_BAUD - 1), Err(BaudError::TooLow));
        assert!(check_baud(F4_APB2_HZ, MIN_BAUD).is_ok());
        // 72 MHz / 16 = 4.5 Mbaud is the top; above it BRR < 16.
        assert_eq!(check_baud(F4_APB2_HZ, 5_000_000), Err(BaudError::TooHigh));
        // 36 MHz / 3 Mbaud = 12: below 16.
        assert_eq!(check_baud(F4_APB1_HZ, 3_000_000), Err(BaudError::TooHigh));
        // 72 MHz / 4 000 000 = 18 exactly, fine; 72 MHz / 3 800 000 =
        // 18.9: BRR 19, 0.3 % slow, fine; 72 MHz / 4 200 000 = 17.1: BRR
        // 17, 0.8 % fast, fine; 4 400 000: 16.4 -> 16, 2.3 % fast: refused.
        assert!(check_baud(F4_APB2_HZ, 4_000_000).is_ok());
        assert!(check_baud(F4_APB2_HZ, 4_200_000).is_ok());
        assert!(matches!(
            check_baud(F4_APB2_HZ, 4_400_000),
            Err(BaudError::Inexact(e)) if e > MAX_BAUD_ERROR_PPM
        ));
        // A slow kernel clock: BRR above 16 bits.
        assert_eq!(check_baud(4_000_000_000, MIN_BAUD), Err(BaudError::TooLow));
    }

    #[test]
    fn f4_table() {
        let u1 = stm32f4_uart_link("USART1").unwrap();
        assert_eq!(u1.tx_dma, ("DMA2_CH7", "DMA2_STREAM7"));
        assert_eq!(u1.rx_dma, ("DMA2_CH2", "DMA2_STREAM2"));
        assert_eq!(u1.kernel_hz, F4_APB2_HZ);
        // RM0090 Rev 23 Table 44: USART1_RX is DMA2 stream 2 (channel 4).
        assert_eq!(u1.rx_stream, (2, 2));
        assert_eq!(stm32f4_uart_link("USART2").unwrap().rx_stream, (1, 5));
        assert_eq!(stm32f4_uart_link("USART3").unwrap().rx_stream, (1, 1));
        assert_eq!(stm32f4_uart_link("USART6").unwrap().rx_stream, (2, 2));
        assert_eq!(dma_stream("DMA2_CH9"), None);
        assert_eq!(dma_stream("BDMA_CH1"), None);
        assert_eq!(stm32f4_uart_link("USART2").unwrap().kernel_hz, F4_APB1_HZ);
        assert!(stm32f4_uart_link("UART4").is_none());
        assert!(stm32f4_uart_link("USART9").is_none());
        // No receive stream on the driver lines' timer streams (DMA2
        // streams 1 and 5).
        for p in ["USART1", "USART2", "USART3", "USART6"] {
            let h = stm32f4_uart_link(p).unwrap();
            assert!(!["DMA2_CH1", "DMA2_CH5"].contains(&h.rx_dma.0), "{p}");
            assert!(!["DMA2_CH1", "DMA2_CH5"].contains(&h.tx_dma.0), "{p}");
        }
    }

    /// The ring holds what the host can have sent without a reply: the
    /// sum ([`ring_bound`]) and the receiver itself, with all of it
    /// arriving before the reader looks (no overrun, every byte once).
    #[test]
    fn ring_holds_everything_the_host_can_have_in_flight() {
        let frame = max_enqueue_frame();
        assert_eq!(frame, 45);
        assert_eq!(MAX_REQUEST_FRAME, kiseki_link::cobs::max_frame_len(512));
        let runner = ring_bound(kiseki_proto::MAX_REQUESTS_IN_FLIGHT, frame);
        let streams = ring_bound(RING_MOTORS * STM32_QUEUE_DEPTH, frame);
        assert_eq!((runner, streams), (6791, 23891));
        let bound = runner.max(streams);
        assert!(bound <= RX_RING, "{bound} > {RX_RING}");
        // The receiver at that fill: a DMA stream that wrote `bound` bytes
        // (wrapping the ring's half once) while nobody read.
        use crate::uart_rx::{LineFlags, RxPort, RxRing};
        use core::sync::atomic::{AtomicU8, Ordering};
        struct Still(u32, u32);
        impl RxPort for Still {
            fn remaining(&self) -> u32 {
                self.0
            }
            fn halves(&self) -> u32 {
                self.1
            }
            fn enabled(&self) -> bool {
                true
            }
            fn stop(&mut self) -> bool {
                true
            }
            fn start(&mut self) {}
            fn line_flags(&self) -> LineFlags {
                LineFlags::default()
            }
        }
        let cap = RX_RING as u32;
        let b = bound as u32;
        let ring: std::vec::Vec<AtomicU8> = (0..RX_RING).map(|i| AtomicU8::new(i as u8)).collect();
        let mut port = Still(cap - b, b / (cap / 2));
        let mut r = RxRing::new(RX_RING);
        let mut out = std::vec![0u8; RX_RING];
        let rd = r.read(&mut port, &ring, &mut out);
        assert_eq!(rd.event, crate::uart_rx::Event::None);
        assert_eq!(rd.n, bound);
        assert!(out[..bound].iter().enumerate().all(|(i, &v)| v == i as u8));
        let _ = Ordering::Relaxed;
    }

    /// The lowest rate carries the largest request and its reply within a
    /// quarter of the host's request timeout (500 ms; `kiseki-host`
    /// `REQUEST_TIMEOUT`), the rate below it not with that margin.
    #[test]
    fn the_lowest_rate_fits_the_request_timeout() {
        // The device's largest message (`uart_link::MAX_MESSAGE`) and its
        // transmit datagram, framed.
        let req = kiseki_link::cobs::max_frame_len(512);
        let reply = kiseki_link::cobs::max_frame_len(kiseki_proto::MIN_LINK_MESSAGE);
        assert!(fits_request_timeout(MIN_BAUD, req, reply, 500));
        assert!(!fits_request_timeout(38_400, req, reply, 500));
    }

    /// The firmware's lowest rate is the printer config's.
    #[cfg(feature = "build")]
    #[test]
    fn min_baud_is_the_configs() {
        assert_eq!(MIN_BAUD, kiseki_board::build_options::UART_BAUD_MIN);
    }
}
