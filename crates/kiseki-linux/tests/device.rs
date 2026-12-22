// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The process device in virtual time: the host's client on a link, a
//! LIS2DW12 modelled at its registers behind the SPI trait.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_fw_support::lis2dw12 as chip;
use kiseki_host::accel::{AccelEnd, AccelStream, Nominal};
use kiseki_host::{Client, HostError};
use kiseki_link::vlink::{VirtualLink, link_pair};
use kiseki_linux::spi::{ErrorKind, ErrorType, Operation, SpiDevice};
use kiseki_linux::{AccelSpec, Spec, TICK_HZ, serve};
use kiseki_proto::{
    AccelConfig, AccelError, AccelKind, AccelRange, AccelRate, AccelStatus, LinkKind,
};
use kiseki_time::{Clock, Joiner, World};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The chip's real rate over its nominal one.
const RATE_ERROR: f64 = 0.013;

#[derive(Default)]
struct Switches {
    /// Every transfer fails.
    dead: AtomicBool,
    /// Longest a transfer takes, µs, once.
    stall_us: Mutex<u64>,
    /// The next transfer panics.
    panic: AtomicBool,
}

struct Chip {
    clock: Clock,
    sw: Arc<Switches>,
    regs: [u8; 0x40],
    fifo: VecDeque<u32>,
    overrun: bool,
    /// Number and time of the next sample while measuring.
    next: Option<(u32, Instant)>,
}

impl Chip {
    fn new(clock: &Clock, sw: &Arc<Switches>, who: u8) -> Self {
        let mut regs = [0; 0x40];
        regs[usize::from(chip::REG_WHO_AM_I)] = who;
        Self {
            clock: clock.clone(),
            sw: sw.clone(),
            regs,
            fifo: VecDeque::new(),
            overrun: false,
            next: None,
        }
    }

    fn run(&mut self) {
        let hz = match self.regs[usize::from(chip::REG_CTRL1)] >> 4 {
            0 => {
                self.next = None;
                return;
            }
            chip::ODR_800 => 800.0,
            _ => 1600.0,
        };
        let period = Duration::from_secs_f64(1.0 / (hz * (1.0 + RATE_ERROR)));
        let now = self.clock.now();
        let (mut k, mut t) = self.next.unwrap_or((0, now + period));
        while t <= now {
            if self.regs[usize::from(chip::REG_FIFO_CTRL)] == chip::FIFO_CTRL_CONTINUOUS {
                if self.fifo.len() == 32 {
                    self.fifo.pop_front();
                    self.overrun = true;
                }
                self.fifo.push_back(k);
            }
            (k, t) = (k + 1, t + period);
        }
        self.next = Some((k, t));
    }
}

impl ErrorType for Chip {
    type Error = ErrorKind;
}

impl SpiDevice for Chip {
    async fn transaction(&mut self, ops: &mut [Operation<'_, u8>]) -> Result<(), ErrorKind> {
        let [Operation::TransferInPlace(b)] = ops else {
            panic!("one in-place transfer");
        };
        assert!(!self.sw.panic.load(Ordering::Relaxed), "injected");
        let stall = std::mem::take(&mut *self.sw.stall_us.lock().unwrap());
        // 8 bits a byte at 4 MHz, and the system call.
        self.clock
            .sleep(Duration::from_micros(30 + 2 * b.len() as u64 + stall));
        if self.sw.dead.load(Ordering::Relaxed) {
            return Err(ErrorKind::Other);
        }
        self.run();
        let reg = b[0] & chip::SPI_ADDR;
        if b[0] & chip::SPI_READ == 0 {
            self.regs[usize::from(reg)] = b[1];
            if reg == chip::REG_FIFO_CTRL && b[1] == chip::FIFO_CTRL_BYPASS {
                self.fifo.clear();
                self.overrun = false;
            }
            self.run();
        } else if reg == chip::REG_FIFO_SAMPLES {
            b[1] = self.fifo.len() as u8 | if self.overrun { chip::FIFO_OVR } else { 0 };
        } else if reg == chip::REG_OUT_X_L {
            let k = self.fifo.pop_front().unwrap_or(0);
            self.overrun = false;
            // X counts the samples (14 bits, left justified).
            let x = ((k as i16) << 2).to_le_bytes();
            b[1..7].copy_from_slice(&[x[0], x[1], 0, 0, 0, 0x10]);
        } else {
            b[1] = self.regs[usize::from(reg)];
        }
        Ok(())
    }
}

struct Rig {
    clock: Clock,
    c: Client<VirtualLink>,
    sw: Arc<Switches>,
    device: Joiner<Result<(), String>>,
}

fn rig(who: u8) -> Rig {
    let clock = World::new(1);
    let (host, dev) = link_pair(&clock, 4096, 7);
    let spec = Spec {
        name: "Bed".into(),
        build_hash: 0x1234_5678_9abc_def0,
        accel: Some(AccelSpec {
            kind: AccelKind::Lis2dw12,
            spidev: "/dev/spidev1.0".into(),
        }),
        rt_priority: None,
    };
    let sw = Arc::new(Switches::default());
    let spi = Chip::new(&clock, &sw, who);
    let c2 = clock.clone();
    let device = clock
        .spawn("device", move || serve(dev, &spec, Some(spi), &c2))
        .unwrap();
    Rig {
        c: Client::new(host),
        clock,
        sw,
        device,
    }
}

fn cfg(kind: AccelKind, rate: AccelRate) -> AccelConfig {
    AccelConfig {
        accel: 0,
        rate,
        range: AccelRange::G8,
        kind,
    }
}

const WHO: u8 = kiseki_proto::lis2dw12::WHO_AM_I;

/// Collect the stream for `s` seconds.
fn collect(r: &mut Rig, stream: &mut AccelStream, s: f64) {
    let end = r.clock.now() + Duration::from_secs_f64(s);
    while r.clock.now() < end {
        // The clock exchange keeps the session alive.
        r.c.clock_sample().unwrap();
        for b in r.c.take_accel() {
            let _ = stream.push(&b);
        }
        r.clock.sleep(Duration::from_millis(20));
    }
}

#[test]
fn it_identifies_as_a_device_with_one_accelerometer_and_nothing_else() {
    let mut r = rig(WHO);
    let i = r.c.identify().unwrap();
    assert_eq!(i.link, LinkKind::Virtual);
    assert_eq!(i.board_hash, 0x1234_5678_9abc_def0);
    assert_eq!(
        (i.caps.motors, i.caps.pins, i.caps.inputs, i.caps.sensors),
        (0, 0, 0, 0)
    );
    assert_eq!(i.caps.tick_rate_hz, TICK_HZ);
    assert_eq!(r.c.identity().unwrap().device_id.as_str(), "bed");
    // The host goes away: the device ends, without an error.
    drop(r.c);
    assert_eq!(r.device.join().unwrap(), Ok(()));
}

#[test]
fn a_stream_arrives_whole_and_its_rate_is_the_chips() {
    let mut r = rig(WHO);
    r.c.identify().unwrap();
    for (rate, hz) in [(AccelRate::Hz1600, 1600.0), (AccelRate::Hz800, 800.0)] {
        r.c.configure_accel(&cfg(AccelKind::Lis2dw12, rate))
            .unwrap();
        let id = r.c.accel_start(0, 10).unwrap();
        let mut s = AccelStream::new(0, 0).with_stream(id);
        collect(&mut r, &mut s, 3.0);
        r.c.accel_stop(0).unwrap();
        assert_eq!((s.lost(), s.overflows().len()), (0, 0), "{hz}");
        let n = s.samples().len();
        assert!(n as f64 > 2.8 * hz, "{hz}: {n}");
        // Every sample once and in order.
        for w in s.samples().windows(2) {
            assert_eq!(w[1].raw[0].wrapping_sub(w[0].raw[0]), 4, "{hz}");
        }
        let fit = s.fit(&Nominal::new(f64::from(TICK_HZ), hz)).unwrap();
        let got = fit.rate_hz(f64::from(TICK_HZ));
        let want = hz * (1.0 + RATE_ERROR);
        assert!((got / want - 1.0).abs() < 1e-3, "{got} {want}");
    }
}

#[test]
fn a_late_poll_is_reported_as_an_overflow_and_the_stream_goes_on() {
    let mut r = rig(WHO);
    r.c.identify().unwrap();
    r.c.configure_accel(&cfg(AccelKind::Lis2dw12, AccelRate::Hz1600))
        .unwrap();
    let id = r.c.accel_start(0, 10).unwrap();
    let mut s = AccelStream::new(0, 0).with_stream(id);
    collect(&mut r, &mut s, 0.5);
    // The host busy with something else for 50 ms: more than the FIFO.
    *r.sw.stall_us.lock().unwrap() = 50_000;
    collect(&mut r, &mut s, 0.5);
    assert_eq!(s.overflows().len(), 1);
    assert_eq!(s.ended(), None);
    assert!(s.samples().len() > 1400, "{}", s.samples().len());
}

#[test]
fn a_bus_that_fails_ends_the_stream_and_the_device_stays() {
    let mut r = rig(WHO);
    r.c.identify().unwrap();
    let c = cfg(AccelKind::Lis2dw12, AccelRate::Hz1600);
    r.c.configure_accel(&c).unwrap();
    let id = r.c.accel_start(0, 10).unwrap();
    let mut s = AccelStream::new(0, 0).with_stream(id);
    collect(&mut r, &mut s, 0.3);
    r.sw.dead.store(true, Ordering::Relaxed);
    collect(&mut r, &mut s, 0.3);
    assert_eq!(s.ended(), Some(AccelEnd::Device(AccelStatus::Bus)));
    assert!(matches!(
        r.c.configure_accel(&c),
        Err(HostError::Invalid(_))
    ));
    r.sw.dead.store(false, Ordering::Relaxed);
    r.c.configure_accel(&c).unwrap();
}

#[test]
fn a_missing_and_another_chip_are_named() {
    for (who, why) in [
        (0x00, AccelError::NoChip),
        (0x33, AccelError::WrongChip(0x33)),
    ] {
        let mut r = rig(who);
        r.c.identify().unwrap();
        let e =
            r.c.configure_accel(&cfg(AccelKind::Lis2dw12, AccelRate::Hz1600))
                .unwrap_err()
                .to_string();
        assert!(e.contains(&kiseki_host::accel_error_text(why)), "{e}");
    }
}

/// The host's session on the device: silence past the host-loss timeout
/// ends a stream, as on a board.
#[test]
fn a_silent_host_ends_the_stream() {
    let mut r = rig(WHO);
    r.c.identify().unwrap();
    r.c.configure_accel(&cfg(AccelKind::Lis2dw12, AccelRate::Hz1600))
        .unwrap();
    let id = r.c.accel_start(0, 60).unwrap();
    r.clock.sleep(Duration::from_secs(10));
    let mut s = AccelStream::new(0, 0).with_stream(id);
    collect(&mut r, &mut s, 1.0);
    let last = s.last_tick().unwrap();
    assert!(last < 7 * u64::from(TICK_HZ), "{last}");
}

/// A bug that ends the accelerometer's thread ends the device, as a panic
/// ends a board's session: it does not go on without its sensor.
#[test]
fn a_panic_of_the_sampling_thread_ends_the_device() {
    let mut r = rig(WHO);
    r.c.identify().unwrap();
    r.sw.panic.store(true, Ordering::Relaxed);
    let c = cfg(AccelKind::Lis2dw12, AccelRate::Hz1600);
    assert!(r.c.configure_accel(&c).is_err());
    assert!(r.device.join().unwrap().is_err());
}
