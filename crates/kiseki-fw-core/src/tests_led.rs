// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Addressable LED chain: chunked writes, atomic latch, latest wins,
//! reset gap, refusals, inert without a chain.
extern crate std;
use super::*;
use std::vec::Vec;

const BUF: usize = 255;
/// Ticks of the mock's reset gap.
const GAP: u32 = 5;

#[derive(Default, Debug)]
struct Mock<const L: bool = true> {
    now: Tick,
    port: LedPort<Chain>,
}

#[derive(Default, Debug)]
struct Chain {
    now: Tick,
    chains: u8,
    /// The frame on the wire ends at this tick.
    busy_until: Option<Tick>,
    /// Ticks one frame takes.
    frame_ticks: u32,
    /// Every frame handed over: (tick, bytes).
    sent: Vec<(Tick, Vec<u8>)>,
    /// `send` while busy or inside the gap (must never happen).
    violations: u32,
    last_end: Option<Tick>,
}

impl<const L: bool> Clock for Mock<L> {
    fn now(&self) -> Tick {
        self.now
    }
}
impl<const L: bool> Pins for Mock<L> {
    fn pin_count(&self) -> u8 {
        0
    }
    fn toggle(&mut self, _pin: u8) {}
}
impl<const L: bool> StepOutput for Mock<L> {
    fn step(&mut self, _motor: u8, _steps: i32) {}
}
impl<const L: bool> DeviceIdentity for Mock<L> {}
impl<const L: bool> EddyProbes for Mock<L> {}
impl<const L: bool> crate::LoadCells for Mock<L> {}
impl<const L: bool> crate::Accelerometers for Mock<L> {}
impl<const L: bool> Thermal for Mock<L> {}
impl<const L: bool> Sensors for Mock<L> {
    fn sensor_count(&self) -> u8 {
        0
    }
    fn read(&mut self, _s: u8) -> u16 {
        0
    }
}
impl LedDriver for Chain {
    fn chains(&self) -> u8 {
        self.chains
    }
    fn busy(&self) -> bool {
        self.busy_until.is_some_and(|t| self.now < t)
    }
    fn send(&mut self, frame: &[u8]) {
        if self.busy() || self.last_end.is_some_and(|e| self.now < e + GAP) {
            self.violations += 1;
        }
        let end = self.now + self.frame_ticks;
        self.busy_until = Some(end);
        self.last_end = Some(end);
        self.sent.push((self.now, frame.to_vec()));
    }
    fn gap_ticks(&self) -> u32 {
        GAP
    }
}
impl<const L: bool> Leds for Mock<L> {
    const LEDS: bool = L;
    fn led_info(&mut self) -> LedInfo {
        self.port.info()
    }
    fn led_write(&mut self, w: &LedWrite, now: Tick) -> bool {
        self.port.drv_mut().now = self.now;
        self.port.write(w, now)
    }
    fn led_poll(&mut self, now: Tick) -> bool {
        self.port.drv_mut().now = self.now;
        self.port.poll(now)
    }
}
impl<const L: bool> Mock<L> {
    fn chain(&self) -> &Chain {
        self.port.drv()
    }
}

#[derive(Default)]
struct Out(Vec<Vec<u8>>);
impl Outbox for Out {
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull> {
        self.0.push(std::vec![0; BUF]);
        Ok(self.0.last_mut().unwrap())
    }
    fn commit(&mut self, len: usize) {
        self.0.last_mut().unwrap().truncate(len);
    }
}

type Dev = Device<Mock, 1, 4, 0>;

fn dev(chains: u8) -> Dev {
    let mut d = Device::new(
        Mock {
            now: 0,
            port: LedPort::new(Chain {
                chains,
                frame_ticks: 20,
                ..Chain::default()
            }),
        },
        Config {
            board_hash: 0,
            link: LinkKind::Virtual,
            tick_rate_hz: 10_000,
            motion_tick_ticks: 10,
            max_segment_order: 3,
            max_message: BUF as u16,
            max_steps_per_tick: 8,
            bootloader: BootloaderKind::Simulated,
            reset_cause: ResetCause::default(),
            watchdog: false,
            bench: false,
        },
    );
    d.hal_mut().now = 1000;
    d
}

fn write(d: &mut Dev, offset: u16, bytes: &[u8], show: Option<u16>) {
    let mut data = [0u8; LED_CHUNK_BYTES];
    data[..bytes.len()].copy_from_slice(bytes);
    raw(
        d,
        &LedWrite {
            chain: 0,
            offset,
            len: bytes.len() as u8,
            data,
            show,
        },
    );
}

fn raw(d: &mut Dev, w: &LedWrite) {
    let mut out = Out::default();
    let mut buf = [0u8; BUF];
    let n = encode(&mut buf, LedWriteTopic::TOPIC_ID, 0, w).unwrap();
    d.handle(&buf[..n], &mut out);
    assert!(out.0.is_empty(), "a topic has no reply");
}

fn info(d: &mut Dev) -> LedInfo {
    let mut out = Out::default();
    let mut buf = [0u8; BUF];
    let n = encode(&mut buf, LedInfoEp::REQ_ID, 7, &()).unwrap();
    d.handle(&buf[..n], &mut out);
    let (_, b) = split(&out.0[0]).unwrap();
    decode(b).unwrap()
}

/// Advance `ticks` device ticks, polling at each.
fn run(d: &mut Dev, ticks: u32) {
    let mut out = Out::default();
    for _ in 0..ticks {
        d.hal_mut().now += 1;
        d.poll(&mut out);
    }
}

#[test]
fn no_chain_is_inert() {
    let mut d = dev(0);
    assert_eq!(
        info(&mut d),
        LedInfo {
            chains: 0,
            max_bytes: 0,
            frames: 0,
            refused: 0
        }
    );
    write(&mut d, 0, &[1, 2, 3], Some(3));
    run(&mut d, 50);
    assert!(d.hal().chain().sent.is_empty());
    assert_eq!(info(&mut d).refused, 1);
}

#[test]
fn capability_is_reported() {
    let mut d = dev(1);
    let i = info(&mut d);
    assert_eq!((i.chains, i.max_bytes), (1, MAX_LED_BYTES as u16));
}

#[test]
fn chunks_are_latched_as_one_frame() {
    let mut d = dev(1);
    let frame: Vec<u8> = (0..80u8).collect();
    // Three chunks; nothing is sent until the one with `show`.
    write(&mut d, 0, &frame[..32], None);
    write(&mut d, 32, &frame[32..64], None);
    run(&mut d, 30);
    assert!(d.hal().chain().sent.is_empty());
    write(&mut d, 64, &frame[64..], Some(80));
    assert_eq!(d.hal().chain().sent.len(), 1, "sent at once when idle");
    assert_eq!(d.hal().chain().sent[0].1, frame);
    assert_eq!(info(&mut d).frames, 1);
}

#[test]
fn partial_update_keeps_the_rest_of_staging() {
    let mut d = dev(1);
    write(&mut d, 0, &[10, 11, 12, 20, 21, 22, 30, 31, 32], Some(9));
    run(&mut d, 40);
    // Only the middle LED changes.
    write(&mut d, 3, &[7, 8, 9], Some(9));
    assert_eq!(
        d.hal().chain().sent.last().unwrap().1,
        [10, 11, 12, 7, 8, 9, 30, 31, 32]
    );
    // A shorter frame (`show` below what was written before).
    run(&mut d, 40);
    write(&mut d, 0, &[], Some(3));
    assert_eq!(d.hal().chain().sent.last().unwrap().1, [10, 11, 12]);
}

#[test]
fn a_frame_latched_during_transmission_waits_and_the_latest_wins() {
    let mut d = dev(1);
    write(&mut d, 0, &[1, 1, 1], Some(3));
    assert_eq!(d.hal().chain().sent.len(), 1);
    // On the wire for 20 ticks. Two more frames arrive meanwhile, the
    // second in two chunks: the first of them is never sent, and no
    // frame mixes the two.
    run(&mut d, 5);
    write(&mut d, 0, &[2, 2, 2], Some(3));
    run(&mut d, 2);
    write(&mut d, 0, &[3], None);
    run(&mut d, 2);
    assert_eq!(d.hal().chain().sent.len(), 1);
    write(&mut d, 1, &[3, 3], Some(3));
    run(&mut d, 60);
    let sent = &d.hal().chain().sent;
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].1, [3, 3, 3]);
    assert_eq!(d.hal().chain().violations, 0);
    assert_eq!(info(&mut d).frames, 3);
}

#[test]
fn a_half_written_frame_is_never_sent() {
    // A waiting frame is the staging content at ITS `show`, whatever
    // chunks follow before the wire is free.
    let mut d = dev(1);
    write(&mut d, 0, &[1, 1, 1, 1, 1, 1], Some(6));
    run(&mut d, 3);
    write(&mut d, 0, &[2, 2, 2, 2, 2, 2], Some(6));
    // First chunk of a third frame, no `show` yet.
    write(&mut d, 0, &[9, 9, 9], None);
    run(&mut d, 60);
    assert_eq!(d.hal().chain().sent[1].1, [2, 2, 2, 2, 2, 2]);
    assert_eq!(d.hal().chain().sent.len(), 2);
}

#[test]
fn reset_gap_between_frames() {
    let mut d = dev(1);
    write(&mut d, 0, &[1], Some(1));
    let t0 = d.hal().chain().sent[0].0;
    write(&mut d, 0, &[2], Some(1));
    run(&mut d, 100);
    let sent = &d.hal().chain().sent;
    assert_eq!(sent.len(), 2);
    // Frame 20 ticks, then at least the gap.
    assert!(sent[1].0 >= t0 + 20 + GAP, "{} {}", sent[1].0, t0);
    assert_eq!(d.hal().chain().violations, 0);
    // Continuous updates: every hand-over respects busy and gap.
    for i in 0..200u32 {
        write(&mut d, 0, &[i as u8], Some(1));
        run(&mut d, 1 + i % 7);
    }
    run(&mut d, 100);
    assert_eq!(d.hal().chain().violations, 0);
    assert_eq!(d.hal().chain().sent.last().unwrap().1, [199]);
}

#[test]
fn out_of_range_writes_change_nothing() {
    let mut d = dev(1);
    write(&mut d, 0, &[5, 5, 5], Some(3));
    run(&mut d, 40);
    let max = MAX_LED_BYTES as u16;
    let base = LedWrite {
        chain: 0,
        offset: 0,
        len: 3,
        data: [9; LED_CHUNK_BYTES],
        show: None,
    };
    let bad = [
        LedWrite { chain: 1, ..base },
        LedWrite {
            offset: max - 2,
            ..base
        },
        LedWrite {
            offset: u16::MAX,
            ..base
        },
        LedWrite {
            len: LED_CHUNK_BYTES as u8 + 1,
            ..base
        },
        LedWrite { len: 255, ..base },
        LedWrite {
            show: Some(0),
            ..base
        },
        LedWrite {
            show: Some(max + 1),
            ..base
        },
    ];
    for w in &bad {
        raw(&mut d, w);
    }
    assert_eq!(info(&mut d).refused, bad.len() as u16);
    run(&mut d, 40);
    assert_eq!(d.hal().chain().sent.len(), 1);
    // Staging is untouched: the next plain show sends the old bytes.
    write(&mut d, 0, &[], Some(3));
    assert_eq!(d.hal().chain().sent.last().unwrap().1, [5, 5, 5]);
    // The last byte of the buffer is writable, and a full frame latches.
    run(&mut d, 40);
    write(&mut d, max - 1, &[0xAB], Some(max));
    let f = &d.hal().chain().sent.last().unwrap().1;
    assert_eq!((f.len(), f[255], f[0]), (256, 0xAB, 5));
}

#[test]
fn works_while_faulted() {
    let mut d = dev(1);
    d.raise_fault(Fault {
        source: FaultSource::System,
        code: FaultCode::InternalError,
        severity: Severity::Shutdown,
        tick: 0,
        detail: 0,
    });
    // The fault record goes out first.
    run(&mut d, 3);
    assert!(d.fault().is_some());
    write(&mut d, 0, &[1, 2, 3], Some(3));
    run(&mut d, 40);
    assert_eq!(d.hal().chain().sent.len(), 1);
}

#[test]
fn an_image_without_the_led_code_answers_unknown_key_and_ignores_writes() {
    let mut d: Device<Mock<false>, 1, 4, 0> = Device::new(
        Mock {
            now: 0,
            port: LedPort::new(Chain {
                chains: 1,
                ..Chain::default()
            }),
        },
        Config {
            board_hash: 0,
            link: LinkKind::Virtual,
            tick_rate_hz: 10_000,
            motion_tick_ticks: 10,
            max_segment_order: 3,
            max_message: BUF as u16,
            max_steps_per_tick: 8,
            bootloader: BootloaderKind::Simulated,
            reset_cause: ResetCause::default(),
            watchdog: false,
            bench: false,
        },
    );
    let mut out = Out::default();
    let mut buf = [0u8; BUF];
    let n = encode(&mut buf, LedInfoEp::REQ_ID, 7, &()).unwrap();
    d.handle(&buf[..n], &mut out);
    let (h, b) = split(&out.0[0]).unwrap();
    assert!(h.key == ERROR_KEY);
    assert_eq!(decode::<WireError>(b).unwrap(), WireError::UnknownKey);
    let w = LedWrite {
        chain: 0,
        offset: 0,
        len: 3,
        data: [1; LED_CHUNK_BYTES],
        show: Some(3),
    };
    let n = encode(&mut buf, LedWriteTopic::TOPIC_ID, 0, &w).unwrap();
    d.handle(&buf[..n], &mut out);
    for _ in 0..50 {
        d.hal_mut().now += 1;
        d.poll(&mut out);
    }
    assert!(d.hal().chain().sent.is_empty());
}
