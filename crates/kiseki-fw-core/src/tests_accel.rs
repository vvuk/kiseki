// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Accelerometer stream (`accel`): configuration job, start and stop,
//! batching with `first`/`left`/`tick`, drops, overflow, bus error, the
//! token bucket, and every way a stream is stopped by the device.
extern crate std;
use super::*;
use std::boxed::Box;
use std::vec::Vec;

const BUF: usize = 255;
const MT: u32 = 10;
/// 10 kHz device ticks: the batch minimum (2 ms) is 20 ticks.
const RATE: u32 = 10_000;
const MIN: u32 = 20;

#[derive(Default, Debug)]
struct Mock<const A: bool, const S: bool = false> {
    now: Tick,
    accels: u8,
    port: AccelPort,
    /// Lend no [`AccelPort`] (a board that declares a count but holds no state).
    no_port: bool,
    /// [`Accelerometers::accel_bus_bit_rate`].
    bit_rate: u32,
    /// Eddy probes (only with `S`).
    eddy_probes: u8,
}

impl<const A: bool, const S: bool> Clock for Mock<A, S> {
    fn now(&self) -> Tick {
        self.now
    }
}
impl<const A: bool, const S: bool> Pins for Mock<A, S> {
    fn pin_count(&self) -> u8 {
        0
    }
    fn toggle(&mut self, _pin: u8) {}
    fn input_count(&self) -> u8 {
        1
    }
    fn read_input(&mut self, _i: u8) -> bool {
        false
    }
    fn configure_input(&mut self, _i: u8, _pull: Option<InputPull>) -> bool {
        true
    }
}
impl<const A: bool, const S: bool> StepOutput for Mock<A, S> {
    fn step(&mut self, _motor: u8, _steps: i32) {}
}
impl<const A: bool, const S: bool> DeviceIdentity for Mock<A, S> {}
/// `S`: the eddy probe shares the accelerometer's DMA channels (K-553),
/// with one eddy probe when [`Mock::eddy_probes`] says so.
impl<const A: bool, const S: bool> EddyProbes for Mock<A, S> {
    const EDDY_PROBE: bool = S;
    fn shares_dma_with_accel(&self) -> bool {
        S
    }
    fn eddy_probe_count(&self) -> u8 {
        self.eddy_probes
    }
}
impl<const A: bool, const S: bool> Thermal for Mock<A, S> {}
impl<const A: bool, const S: bool> Leds for Mock<A, S> {}
impl<const A: bool, const S: bool> crate::LoadCells for Mock<A, S> {}
impl<const A: bool, const S: bool> Accelerometers for Mock<A, S> {
    const ACCEL: bool = A;
    fn accel_count(&self) -> u8 {
        self.accels
    }
    fn accel_port(&mut self) -> Option<&mut AccelPort> {
        (!self.no_port).then_some(&mut self.port)
    }
    fn accel_bus_bit_rate(&self) -> u32 {
        self.bit_rate
    }
}
impl<const A: bool, const S: bool> Sensors for Mock<A, S> {
    fn sensor_count(&self) -> u8 {
        0
    }
    fn read(&mut self, _s: u8) -> u16 {
        0
    }
}

/// An outbox that holds `cap` datagrams (topics keep no reply reserve here).
struct Out(Vec<Vec<u8>>, usize);
impl Default for Out {
    fn default() -> Self {
        Self(Vec::new(), usize::MAX)
    }
}
impl Outbox for Out {
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull> {
        if self.0.len() >= self.1 {
            return Err(OutboxFull);
        }
        self.0.push(std::vec![0; BUF]);
        Ok(self.0.last_mut().unwrap())
    }
    fn commit(&mut self, len: usize) {
        self.0.last_mut().unwrap().truncate(len);
    }
}
/// A bounded outbox as the firmware's (`ChannelOutbox`): a stream's batch
/// only while no more than [`STREAM_QUEUED_MAX`] datagrams are queued.
#[derive(Default)]
struct Bounded(Out);
impl Outbox for Bounded {
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull> {
        self.0.grant()
    }
    fn grant_stream(&mut self) -> Result<&mut [u8], OutboxFull> {
        if self.0.0.len() > STREAM_QUEUED_MAX {
            return Err(OutboxFull);
        }
        self.0.grant_topic()
    }
    fn commit(&mut self, len: usize) {
        self.0.commit(len);
    }
}

impl Out {
    fn take<T: for<'a> serde::Deserialize<'a>>(&mut self, key: WireKey) -> Vec<T> {
        let mut r = Vec::new();
        self.0.retain(|m| {
            let Ok((h, b)) = split(m) else { return false };
            if h.key == key {
                r.push(decode::<T>(b).unwrap());
                false
            } else {
                true
            }
        });
        r
    }
}

struct Rig<const A: bool, const S: bool = false> {
    hal: Mock<A, S>,
    m: MotionCtx<'static, 1, 4, 0>,
    l: LinkCtx<'static, 1, 4, 0>,
}

fn rig<const A: bool>(accels: u8) -> Rig<A> {
    rig_on::<A, false>(accels, 0)
}

/// A rig whose link is a CAN bus of `bit_rate` bit/s (0: point to point).
fn rig_on<const A: bool, const S: bool>(accels: u8, bit_rate: u32) -> Rig<A, S> {
    let hal = Mock::<A, S> {
        now: 1000,
        accels,
        port: AccelPort::new(),
        no_port: false,
        bit_rate,
        eddy_probes: u8::from(S),
    };
    let sh: &'static mut Shared<1, 4> = Box::leak(Box::default());
    let m_core = Box::leak(Box::new(core::mem::MaybeUninit::uninit()));
    let (m, l) = ctx::split(
        sh,
        m_core,
        &hal,
        Config {
            board_hash: 0,
            link: if bit_rate == 0 {
                LinkKind::Virtual
            } else {
                LinkKind::Can
            },
            tick_rate_hz: RATE,
            motion_tick_ticks: MT,
            max_segment_order: 3,
            max_message: BUF as u16,
            max_steps_per_tick: 8,
            bootloader: BootloaderKind::Simulated,
            reset_cause: ResetCause::default(),
            watchdog: false,
            bench: false,
        },
    );
    Rig { hal, m, l }
}

impl<const A: bool, const S: bool> Rig<A, S> {
    fn send<T: Serialize>(&mut self, key: WireKey, body: &T) -> Out {
        let mut buf = [0u8; BUF];
        let n = encode(&mut buf, key, 1, body).unwrap();
        let mut o = Out::default();
        let now = self.hal.now;
        self.l.handle(&mut self.hal, &buf[..n], now, &mut o);
        self.pump(&mut o);
        o
    }
    fn reply<T: for<'a> serde::Deserialize<'a>>(
        &mut self,
        key: WireKey,
        body: &impl Serialize,
    ) -> T {
        let mut o = self.send(key, body);
        let mut v: Vec<T> = o.take(key);
        assert_eq!(v.len(), 1, "one reply");
        v.remove(0)
    }
    /// Motion ticks (M and H run; host watch included) up to `ticks` later.
    fn run(&mut self, ticks: u32) {
        for _ in 0..ticks / MT {
            self.hal.now = self.hal.now.wrapping_add(MT);
            self.m.tick(&mut self.hal);
        }
        let mut o = Out::default();
        self.pump(&mut o);
    }
    fn pump(&mut self, o: &mut Out) {
        for _ in 0..8 {
            if !self.l.pump(o) {
                break;
            }
        }
    }
    fn flush(&mut self) -> Vec<AccelBatch> {
        let mut o = Out::default();
        self.flush_into(&mut o)
    }
    fn flush_into(&mut self, o: &mut Out) -> Vec<AccelBatch> {
        let now = self.hal.now;
        self.l.flush_accel_batches(&mut self.hal, now, o);
        o.take(AccelTopic::TOPIC_ID)
    }
    fn configure(&mut self) {
        let r: AccelConfigResult = {
            let mut o = self.send(AccelConfigEp::REQ_ID, &cfg());
            assert!(
                o.take::<AccelConfigResult>(AccelConfigEp::RESP_ID)
                    .is_empty()
            );
            let job = self.l.take_accel_job(&mut self.hal).unwrap();
            assert_eq!(job.cfg, cfg());
            assert_eq!(self.l.take_accel_job(&mut self.hal), None, "taken once");
            let mut o = Out::default();
            self.l
                .finish_accel_job(&mut self.hal, Ok(AccelChipId { devid: 0xE5 }), &mut o);
            o.take::<AccelConfigResult>(AccelConfigEp::RESP_ID)
                .remove(0)
        };
        assert_eq!(r, Ok(AccelChipId { devid: 0xE5 }));
    }
    fn stream(&mut self, on: bool) -> AccelStreamResult {
        self.reply(
            AccelStreamEp::REQ_ID,
            &AccelStream {
                accel: 0,
                on,
                seconds: 60,
                stream: 5,
            },
        )
    }
    /// `n` entries read at successive ticks, the FIFO emptied by the last.
    fn push_n(&mut self, n: usize, from: u16) {
        for k in 0..n {
            let v = from.wrapping_add(k as u16);
            let left = (n - 1 - k).min(40) as u8;
            let t = self.hal.now.wrapping_add(k as u32);
            self.l.accel_push(&mut self.hal, 0, t, left, raw(v));
        }
    }
    /// Start a stream of `seconds`.
    fn start_for(&mut self, seconds: u16) -> AccelStreamResult {
        self.reply(
            AccelStreamEp::REQ_ID,
            &AccelStream {
                accel: 0,
                on: true,
                seconds,
                stream: 6,
            },
        )
    }
    /// Arm a trigger on input 0 for motor 0 (input configured, motor
    /// enabled, group joined), as homing does; M takes it in on its tick.
    fn arm(&mut self) -> Out {
        let g = GroupRef { group: 0, seq: 1 };
        let c: InputConfigResult = self.reply(
            InputConfigEp::REQ_ID,
            &InputConfig {
                input: 0,
                pull: Some(InputPull::Up),
            },
        );
        c.unwrap();
        let _ = self.send(
            MotorEnableEp::REQ_ID,
            &MotorEnable {
                motor: 0,
                enable: true,
            },
        );
        self.run(MT);
        let _ = self.send(
            GroupJoinEp::REQ_ID,
            &GroupJoin {
                group: g,
                motors: 1,
                keepalive_ticks: 0,
            },
        );
        self.run(MT);
        let mut o = self.send(
            TriggerArmEp::REQ_ID,
            &TriggerArm {
                group: g,
                condition: TriggerCondition::Digital {
                    input: 0,
                    level: true,
                    min_ticks: 0,
                },
                alive_ticks: 0,
            },
        );
        // M takes the arming in on its tick; its reply comes through L.
        self.hal.now = self.hal.now.wrapping_add(MT);
        self.m.tick(&mut self.hal);
        self.pump(&mut o);
        o
    }
}

fn cfg() -> AccelConfig {
    AccelConfig {
        accel: 0,
        kind: AccelKind::Adxl345,
        rate: AccelRate::Hz1600,
        range: AccelRange::G16,
    }
}

fn raw(v: u16) -> [u8; 6] {
    let b = v.to_le_bytes();
    [b[0], b[1], 0, 0, b[0], b[1]]
}

fn x_of(b: &AccelBatch, i: usize) -> u16 {
    b.sample(i).unwrap()[0] as u16
}

#[test]
fn an_image_without_the_accelerometer_answers_unknown_key() {
    let mut r = rig::<false>(1);
    for key in [AccelConfigEp::REQ_ID, AccelStreamEp::REQ_ID] {
        let mut o = if key == AccelConfigEp::REQ_ID {
            r.send(key, &cfg())
        } else {
            r.send(
                key,
                &AccelStream {
                    accel: 0,
                    on: true,
                    seconds: 60,
                    stream: 1,
                },
            )
        };
        let e: Vec<WireError> = o.take(ERROR_KEY);
        assert_eq!(e, [WireError::UnknownKey]);
    }
    r.l.accel_push(&mut r.hal, 0, 1, 0, raw(1));
    assert!(r.flush().is_empty());
    assert_eq!(r.l.accel_run(&mut r.hal, 0), None);
}

#[test]
fn a_board_that_lends_no_port_has_no_accelerometer() {
    let mut r = rig::<true>(1);
    r.hal.no_port = true;
    let c: AccelConfigResult = r.reply(AccelConfigEp::REQ_ID, &cfg());
    assert_eq!(c, Err(AccelError::NoSuchAccel));
    assert_eq!(r.stream(true), Err(AccelError::NoSuchAccel));
    assert_eq!(r.l.take_accel_job(&mut r.hal), None);
    r.l.accel_push(&mut r.hal, 0, 1, 0, raw(1));
    r.l.accel_event(&mut r.hal, 0, AccelStatus::Bus);
    assert!(r.flush().is_empty());
    assert_eq!(r.l.accel_run(&mut r.hal, 0), None);
}

#[test]
fn configure_start_stream_and_batches_carry_first_left_tick() {
    let mut r = rig::<true>(1);
    assert_eq!(r.stream(true), Err(AccelError::NotConfigured));
    r.configure();
    assert_eq!(r.l.accel_run(&mut r.hal, 0), None, "boots off");
    assert_eq!(r.stream(true), Ok(()));
    let run = r.l.accel_run(&mut r.hal, 0).unwrap();
    assert_eq!(run.cfg, cfg());
    // A full FIFO (32 entries) drained in one poll: four batches, `left`
    // counting down to 0 on the last.
    r.push_n(32, 0);
    let mut got = Vec::new();
    for _ in 0..4 {
        r.hal.now += MIN;
        got.extend(r.flush());
    }
    assert_eq!(got.len(), 4);
    for (i, b) in got.iter().enumerate() {
        assert_eq!(b.first, (i * 8) as u16);
        assert_eq!(b.count, 8);
        assert_eq!(b.status, AccelStatus::Ok);
        assert_eq!(b.dropped, 0);
        assert_eq!(
            usize::from(b.left),
            32 - 8 * (i + 1),
            "entries after the last read"
        );
        assert_eq!(b.stream, 5, "the start's stream id");
        assert_eq!(
            b.read_tick(),
            1000 + 8 * i as u32 + 7,
            "read start of the last sample"
        );
        for k in 0..8 {
            assert_eq!(usize::from(x_of(b, k)), i * 8 + k);
        }
    }
    // Indices go on across polls; a partial batch waits for its eighth.
    r.push_n(5, 32);
    r.hal.now += MIN;
    assert!(r.flush().is_empty());
    r.push_n(3, 37);
    r.hal.now += MIN;
    let b = r.flush();
    assert_eq!((b[0].first, b[0].count), (32, 8));
    // A second start is refused and changes nothing; a stop is Ok, twice.
    assert_eq!(r.stream(true), Err(AccelError::Streaming));
    assert_eq!(r.l.accel_run(&mut r.hal, 0).unwrap().run, run.run);
    assert_eq!(r.stream(false), Ok(()));
    assert_eq!(r.stream(false), Ok(()));
    assert_eq!(r.l.accel_run(&mut r.hal, 0), None);
    r.push_n(8, 0);
    assert!(r.flush().is_empty(), "nothing pushed after the stop");
    // A restart begins at index 0 with a new run id.
    assert_eq!(r.stream(true), Ok(()));
    assert_ne!(r.l.accel_run(&mut r.hal, 0).unwrap().run, run.run);
    r.push_n(8, 100);
    r.hal.now += MIN;
    assert_eq!(r.flush()[0].first, 0);
}

#[test]
fn bad_requests_are_refused_with_a_defined_answer() {
    let mut r = rig::<true>(1);
    let bad = AccelConfig { accel: 1, ..cfg() };
    let res: AccelConfigResult = r.reply(AccelConfigEp::RESP_ID, &bad);
    assert_eq!(res, Err(AccelError::NoSuchAccel));
    assert_eq!(
        r.reply::<AccelStreamResult>(
            AccelStreamEp::REQ_ID,
            &AccelStream {
                accel: 9,
                on: true,
                seconds: 60,
                stream: 1,
            }
        ),
        Err(AccelError::NoSuchAccel)
    );
    // Two configurations at once: the second is Busy.
    let mut o = r.send(AccelConfigEp::REQ_ID, &cfg());
    assert!(
        o.take::<AccelConfigResult>(AccelConfigEp::RESP_ID)
            .is_empty()
    );
    let res: AccelConfigResult = r.reply(AccelConfigEp::RESP_ID, &cfg());
    assert_eq!(res, Err(AccelError::Busy));
    // A failed job leaves it unconfigured; the error is the reply.
    let _ = r.l.take_accel_job(&mut r.hal).unwrap();
    let mut o = Out::default();
    r.l.finish_accel_job(&mut r.hal, Err(AccelError::WrongChip(0x00)), &mut o);
    assert_eq!(
        o.take::<AccelConfigResult>(AccelConfigEp::RESP_ID),
        [Err(AccelError::WrongChip(0))]
    );
    assert_eq!(r.stream(true), Err(AccelError::NotConfigured));
    // A finish without a taken job sends nothing; a cancelled job neither.
    let mut o = Out::default();
    r.l.finish_accel_job(&mut r.hal, Ok(AccelChipId { devid: 0xE5 }), &mut o);
    assert!(o.0.is_empty());
    let _ = r.send(AccelConfigEp::REQ_ID, &cfg());
    r.l.cancel_accel_job(&mut r.hal);
    assert_eq!(r.l.take_accel_job(&mut r.hal), None);
    // Configuring while streaming is refused.
    r.configure();
    assert_eq!(r.stream(true), Ok(()));
    let res: AccelConfigResult = r.reply(AccelConfigEp::RESP_ID, &cfg());
    assert_eq!(res, Err(AccelError::Streaming));
    // Garbage bodies are a wire error, never a panic.
    let mut buf = [0u8; 8];
    let n = encode(&mut buf, AccelStreamEp::REQ_ID, 1, &0xFFu8).unwrap();
    let mut o = Out::default();
    let now = r.hal.now;
    r.l.handle(&mut r.hal, &buf[..n], now, &mut o);
    assert_eq!(o.take::<WireError>(ERROR_KEY), [WireError::DeserFailed]);
    // Wild values from the board are bounded: `left` clamps to 32, an
    // unknown index is ignored.
    r.l.accel_push(&mut r.hal, 7, 0, 0, raw(0));
    for k in 0..8u16 {
        r.l.accel_push(&mut r.hal, 0, u32::MAX, 255, raw(k));
    }
    r.hal.now += MIN;
    let b = r.flush();
    assert_eq!((b[0].left, b[0].read_tick()), (32, u32::MAX));
}

#[test]
fn samples_beyond_every_buffer_are_dropped_and_counted() {
    let mut r = rig::<true>(1);
    r.configure();
    r.stream(true).unwrap();
    // Nothing flushed: a partly filled batch (7), then a whole FIFO drained
    // by a late poll (32): all 39 fit, so does one more (five batches);
    // the next 8 drop.
    r.push_n(7, 0);
    r.push_n(32, 7);
    r.push_n(1, 39);
    r.push_n(8, 40);
    r.hal.now += 4 * MIN;
    let b = r.flush();
    assert_eq!(b.len(), 4, "the burst: four at once");
    assert_eq!(
        b.iter().map(|b| b.first).collect::<Vec<_>>(),
        [0, 8, 16, 24]
    );
    assert!(b.iter().all(|b| b.dropped == 0));
    r.hal.now += MIN;
    let b = r.flush();
    assert_eq!((b.len(), b[0].first, b[0].dropped), (1, 32, 0));
    // The drop is reported in the next batch and seen as an index gap.
    r.push_n(8, 48);
    r.hal.now += MIN;
    let c = r.flush();
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].first, 48, "40..=47 dropped: the gap is 40..48");
    assert_eq!(c[0].dropped, 8);
    assert_eq!(x_of(&c[0], 0), 48);
}

#[test]
fn the_token_bucket_bounds_the_batch_rate() {
    let mut r = rig::<true>(1);
    r.configure();
    r.stream(true).unwrap();
    let mut sent = 0;
    let mut next = 0u16;
    // A board pushing far faster than any chip: 800 samples in 50 ms.
    for _ in 0..50 {
        r.push_n(16, next);
        next = next.wrapping_add(16);
        r.hal.now += 10; // 1 ms
        sent += r.flush().len();
    }
    // 50 ms at one per 2 ms plus the burst of 4.
    assert!(sent <= 25 + ACCEL_BATCH_BURST as usize, "{sent}");
    assert!(sent >= 25, "{sent}");
}

#[test]
fn a_full_outbox_keeps_the_batch_for_later() {
    let mut r = rig::<true>(1);
    r.configure();
    r.stream(true).unwrap();
    r.push_n(8, 0);
    r.hal.now += MIN;
    let mut full = Out(Vec::new(), 0);
    assert!(r.flush_into(&mut full).is_empty());
    r.hal.now += MIN;
    let b = r.flush();
    assert_eq!((b.len(), b[0].first), (1, 0), "retried, not lost");
}

#[test]
fn overflow_is_flagged_and_a_bus_error_ends_the_stream_with_its_status() {
    let mut r = rig::<true>(1);
    r.configure();
    r.stream(true).unwrap();
    r.l.accel_event(&mut r.hal, 0, AccelStatus::Overflow);
    r.push_n(8, 0);
    r.push_n(8, 8);
    r.hal.now += 2 * MIN;
    let b = r.flush();
    assert_eq!(b[0].status, AccelStatus::Overflow);
    assert_eq!(b[1].status, AccelStatus::Ok, "flag cleared once reported");
    r.push_n(3, 16);
    r.l.accel_event(&mut r.hal, 0, AccelStatus::Bus);
    assert_eq!(r.l.accel_run(&mut r.hal, 0), None, "stopped");
    r.push_n(3, 19);
    r.hal.now += MIN;
    let b = r.flush();
    assert_eq!(b.len(), 1);
    assert_eq!(
        (b[0].status, b[0].first, b[0].count),
        (AccelStatus::Bus, 16, 3)
    );
    r.hal.now += MIN;
    assert!(r.flush().is_empty(), "sent once");
    // An empty terminal batch still goes out.
    r.stream(true).unwrap();
    r.l.accel_event(&mut r.hal, 0, AccelStatus::NotConfigured);
    r.hal.now += MIN;
    let b = r.flush();
    assert_eq!(
        (b[0].status, b[0].count, b[0].first),
        (AccelStatus::NotConfigured, 0, 0)
    );
    // Events while stopped do nothing.
    r.l.accel_event(&mut r.hal, 0, AccelStatus::Bus);
    assert!(r.flush().is_empty());
}

#[test]
fn halt_fault_clear_and_link_loss_stop_the_stream() {
    let mut r = rig::<true>(1);
    r.configure();
    r.stream(true).unwrap();
    let _ = r.send(HaltEp::REQ_ID, &Halt);
    assert_eq!(r.l.accel_run(&mut r.hal, 0), None, "halt");
    r.stream(true).unwrap();
    let _ = r.send(ClearFaultEp::REQ_ID, &ClearFault);
    assert_eq!(r.l.accel_run(&mut r.hal, 0), None, "fault clear");
    r.stream(true).unwrap();
    r.l.host_link_lost(&mut r.hal);
    assert_eq!(r.l.accel_run(&mut r.hal, 0), None, "link lost");
    // The configuration survives every stop.
    assert_eq!(r.stream(true), Ok(()));
}

#[test]
fn the_host_loss_timeout_and_a_latched_fault_stop_the_stream() {
    let mut r = rig::<true>(1);
    r.configure();
    r.stream(true).unwrap();
    // The device's default host-loss timeout (5 s at 10 kHz); stream
    // requests count as host traffic, nothing else comes.
    r.run((HOST_TIMEOUT_DEFAULT_MS + 100) * 10);
    assert!(!r.l.host_active());
    r.push_n(8, 0);
    r.hal.now += MIN;
    assert!(r.flush().is_empty());
    assert_eq!(
        r.l.accel_run(&mut r.hal, 0),
        None,
        "stopped at the flush after expiry"
    );
    // A latched fault (StopMotion from board code) stops it as well, and
    // a start is refused until the fault is cleared.
    let mut r = rig::<true>(1);
    r.configure();
    r.stream(true).unwrap();
    let f = Fault {
        source: FaultSource::System,
        code: FaultCode::InternalError,
        severity: Severity::StopMotion,
        tick: 0,
        detail: 0,
    };
    r.m.raise_fault(&mut r.hal, f);
    r.run(MT);
    r.hal.now += MIN;
    let _ = r.flush();
    assert_eq!(r.l.accel_run(&mut r.hal, 0), None);
    assert_eq!(r.stream(true), Err(AccelError::Faulted));
    let _ = r.send(ClearFaultEp::REQ_ID, &ClearFault);
    r.run(MT); // M clears its latch on its next tick
    assert_eq!(r.stream(true), Ok(()));
    // Locked out: configuration refused.
    r.stream(false).unwrap();
    r.m.lock_out(
        &mut r.hal,
        Fault {
            severity: Severity::Shutdown,
            ..f
        },
    );
    r.run(MT);
    let res: AccelConfigResult = r.reply(AccelConfigEp::RESP_ID, &cfg());
    assert_eq!(res, Err(AccelError::Faulted));
}

#[test]
fn indices_wrap_at_u16() {
    let mut r = rig::<true>(1);
    r.configure();
    r.stream(true).unwrap();
    let mut firsts = Vec::new();
    for i in 0..(65_536 / 8 + 2) {
        r.push_n(8, (i * 8) as u16);
        r.hal.now += MIN;
        firsts.extend(r.flush().iter().map(|b| b.first));
    }
    assert_eq!(firsts.len(), 65_536 / 8 + 2);
    assert_eq!(firsts[8191], 65_528);
    assert_eq!(firsts[8192], 0, "wrapped");
}

#[test]
fn a_stream_ends_at_its_time_limit_and_says_so() {
    // Review F2: the stream's own bound, whatever the host-loss timeout.
    let mut r = rig::<true>(1);
    r.configure();
    assert_eq!(r.start_for(0), Err(AccelError::NoDuration), "no duration");
    assert_eq!(r.l.accel_run(&mut r.hal, 0), None);
    let _ = r.send(HostTimeoutEp::REQ_ID, &Some(HostTimeout::Off));
    assert_eq!(r.start_for(2), Ok(()));
    // 2 s at 10 kHz; flushes every 2 ms with a batch each.
    let mut got = Vec::new();
    let mut next = 0u16;
    for _ in 0..999 {
        r.push_n(8, next);
        next = next.wrapping_add(8);
        r.hal.now += MIN;
        got.extend(r.flush());
    }
    assert!(r.l.accel_run(&mut r.hal, 0).is_some(), "1.998 s: runs");
    assert!(got.iter().all(|b| b.status == AccelStatus::Ok));
    r.push_n(8, next);
    r.hal.now += MIN;
    let last = r.flush();
    assert_eq!(r.l.accel_run(&mut r.hal, 0), None, "2 s: ended");
    let end = last.last().unwrap();
    assert_eq!(end.status, AccelStatus::TimeLimit);
    assert!(end.status.terminal());
    // The complete batch pushed before the end still went out first.
    assert_eq!(last.len(), 2);
    assert_eq!((last[0].first, last[0].status), (next, AccelStatus::Ok));
    assert_eq!((end.first, end.count), (next.wrapping_add(8), 0));
    for _ in 0..10 {
        r.push_n(8, 0);
        r.hal.now += MIN;
        assert!(r.flush().is_empty(), "nothing after the end");
    }
    // A longer request is clamped to ACCEL_STREAM_MAX_S.
    assert_eq!(r.start_for(u16::MAX), Ok(()));
    let per_s = RATE;
    for _ in 0..(ACCEL_STREAM_MAX_S - 1) {
        r.hal.now += per_s;
        let _ = r.flush();
    }
    assert!(r.l.accel_run(&mut r.hal, 0).is_some(), "119 s: runs");
    r.hal.now += per_s;
    let b = r.flush();
    assert_eq!(r.l.accel_run(&mut r.hal, 0), None, "120 s: ended");
    assert_eq!(b.last().unwrap().status, AccelStatus::TimeLimit);
    // A backwards tick step counts nothing towards the limit.
    assert_eq!(r.start_for(1), Ok(()));
    let _ = r.flush();
    r.hal.now = r.hal.now.wrapping_sub(5 * RATE);
    let _ = r.flush();
    r.hal.now += RATE - 1;
    let _ = r.flush();
    assert!(r.l.accel_run(&mut r.hal, 0).is_some());
    r.hal.now += 1;
    let _ = r.flush();
    assert_eq!(r.l.accel_run(&mut r.hal, 0), None);
}

#[test]
fn a_trigger_armed_refuses_a_start_and_arming_ends_a_running_stream() {
    // Review F1: a stream and an armed trigger exclude each other.
    let mut r = rig::<true>(1);
    r.configure();
    assert_eq!(r.start_for(60), Ok(()));
    // Five complete batches wait (a late poll), none sent yet.
    r.push_n(40, 0);
    let mut o = r.arm();
    let ack: Vec<ArmResult> = o.take(TriggerArmEp::RESP_ID);
    assert!(matches!(ack.as_slice(), [Ok(_)]), "{ack:?}");
    assert_eq!(r.l.accel_run(&mut r.hal, 0), None, "arming ended it");
    // Only the empty terminal batch goes out: nothing of the stream's data
    // queues ahead of the trigger's messages.
    r.hal.now += 4 * MIN;
    let b = r.flush();
    assert_eq!(b.len(), 1, "{b:?}");
    assert_eq!(
        (b[0].status, b[0].count, b[0].first),
        (AccelStatus::TriggerArmed, 0, 40)
    );
    r.hal.now += 4 * MIN;
    assert!(r.flush().is_empty());
    // While armed, a start is refused and nothing is sent.
    assert_eq!(r.start_for(60), Err(AccelError::TriggerArmed));
    assert_eq!(r.l.accel_run(&mut r.hal, 0), None);
    // Disarmed: a start is taken again.
    let _ = r.send(GroupDisarmEp::REQ_ID, &GroupRef { group: 0, seq: 1 });
    r.run(MT);
    assert_eq!(r.start_for(60), Ok(()));
}

#[test]
fn a_start_that_raced_an_arming_is_ended_at_the_next_flush() {
    // The arming request reached L first and M published it later: a start
    // L took in between (it saw no armed trigger yet) ends at the next
    // flush. Simulated by starting while armed through the state directly
    // is impossible from the wire, so: arm, then force the stream state on
    // as a racing start would have left it.
    let mut r = rig::<true>(1);
    r.configure();
    let _ = r.arm();
    assert_eq!(r.start_for(60), Err(AccelError::TriggerArmed));
    if let Some(port) = r.hal.accel_port() {
        port.accels[0].start(0, MIN, 600_000, 0);
    }
    assert!(r.l.accel_run(&mut r.hal, 0).is_some());
    r.push_n(16, 0);
    r.hal.now += 4 * MIN;
    let b = r.flush();
    assert_eq!(r.l.accel_run(&mut r.hal, 0), None);
    assert_eq!(b.len(), 1);
    assert_eq!((b[0].status, b[0].count), (AccelStatus::TriggerArmed, 0));
}

#[test]
fn the_device_bounds_the_rate_to_half_its_can_bus() {
    // Review F3: whoever asks, a rate whose batches need more than 50 % of
    // the device's own CAN bus is refused, and the bucket never sends
    // faster than that share.
    let fast = AccelConfig {
        rate: AccelRate::Hz3200,
        ..cfg()
    };
    for (bit_rate, rate, ok) in [
        (500_000, AccelRate::Hz3200, false),
        (1_000_000, AccelRate::Hz3200, true),
        (500_000, AccelRate::Hz1600, true),
        (250_000, AccelRate::Hz1600, false),
        (250_000, AccelRate::Hz800, true),
        (0, AccelRate::Hz3200, true),
    ] {
        let mut r = rig_on::<true, false>(1, bit_rate);
        let c = AccelConfig { rate, ..fast };
        let mut o = r.send(AccelConfigEp::REQ_ID, &c);
        let res: Vec<AccelConfigResult> = o.take(AccelConfigEp::RESP_ID);
        if ok {
            assert!(res.is_empty(), "{bit_rate} {rate:?}: a job, no reply yet");
            assert!(r.l.take_accel_job(&mut r.hal).is_some());
        } else {
            assert_eq!(res, [Err(AccelError::BusShare)], "{bit_rate} {rate:?}");
            assert_eq!(r.l.take_accel_job(&mut r.hal), None);
            assert_eq!(r.start_for(60), Err(AccelError::NotConfigured));
        }
    }
    // A CAN board that gives no bit rate: unknown bus, every rate refused
    // (fails closed).
    let mut r = rig_on::<true, false>(1, 1_000_000);
    r.hal.bit_rate = 0;
    for rate in [AccelRate::Hz800, AccelRate::Hz1600, AccelRate::Hz3200] {
        let res: AccelConfigResult =
            r.reply(AccelConfigEp::RESP_ID, &AccelConfig { rate, ..cfg() });
        assert_eq!(res, Err(AccelError::BusShare), "{rate:?}");
    }
    // The bucket at 500 kbit/s: one batch per 5 ms (50 ticks here) on
    // average, whatever the board pushes.
    let mut r = rig_on::<true, false>(1, 500_000);
    r.configure();
    r.start_for(60).unwrap();
    let (mut sent, mut next) = (0usize, 0u16);
    for _ in 0..1000 {
        r.push_n(16, next);
        next = next.wrapping_add(16);
        r.hal.now += 10; // 1 ms
        sent += r.flush().len();
    }
    // 1 s: 200 batches plus the burst, never more.
    assert!(sent <= 200 + ACCEL_BATCH_BURST as usize, "{sent}");
    assert!(sent >= 199, "{sent}");
    // 200 batches/s x 1250 bit = 250 kbit/s = 50 % of 500 kbit/s.
}

#[test]
fn a_batch_goes_only_into_an_empty_bounded_outbox() {
    // Delta review D1 of ksk-qrcv (ksk-dq4h): with anything else queued the
    // stream sends nothing; into an empty queue one batch per flush, never
    // its burst; a refused batch waits in its buffer, is not a drop and is
    // not counted in `tx_dropped`.
    let mut r = rig::<true>(1);
    r.configure();
    r.stream(true).unwrap();
    r.push_n(40, 0); // five complete batches
    r.hal.now += MIN;
    let dropped = r.l.counters().tx_dropped;
    let mut o = Bounded::default();
    o.0.0.push(std::vec![0u8; 4]); // another topic waits
    let now = r.hal.now;
    r.l.flush_accel_batches(&mut r.hal, now, &mut o);
    assert_eq!(o.0.0.len(), 1, "nothing behind another datagram");
    let mut firsts = Vec::new();
    for _ in 0..5 {
        let mut o = Bounded::default();
        r.hal.now += MIN;
        let now = r.hal.now;
        r.l.flush_accel_batches(&mut r.hal, now, &mut o);
        let b = o.0.take::<AccelBatch>(AccelTopic::TOPIC_ID);
        assert_eq!(b.len(), 1, "one batch per flush into an empty queue");
        firsts.push(b[0].first);
    }
    assert_eq!(firsts, [0, 8, 16, 24, 32], "in order, none lost");
    assert_eq!(r.l.counters().tx_dropped, dropped);
    // An unbounded outbox still takes the burst.
    r.push_n(40, 40);
    r.hal.now += ACCEL_BATCH_BURST * MIN;
    assert_eq!(r.flush().len(), ACCEL_BATCH_BURST as usize);
}

#[test]
fn the_bus_share_interval_rounds_up() {
    // Delta review D3: a cap errs towards sending less. 3000.0012 us at
    // 833 333 bit/s is 3001 us; 3001 us at an odd 12 345 678 Hz is
    // 37 049.38 ticks, 37 050.
    assert_eq!(crate::accel::batch_min_ticks(12_345_678, 833_333), 37_050);
    assert_eq!(crate::accel::batch_min_ticks(10_000_000, 1_000_000), 25_000);
    assert_eq!(crate::accel::batch_min_ticks(1_000_000, 500_000), 5_000);
    assert_eq!(crate::accel::batch_min_ticks(12_345_678, 0), 24_692);
}

// ------------------------------------------- DMA shared with the eddy probe

/// A device whose eddy probe and accelerometer share DMA channels (K-553).
fn shared() -> Rig<true, true> {
    rig_on::<true, true>(1, 0)
}

fn eddy_cfg() -> EddyProbeConfig {
    EddyProbeConfig {
        eddy_probe: 0,
        bus: kiseki_proto::EddyProbeBus::Board(0),
        bus_mode: 0,
        address: 0x2A,
        channel: 0,
        rcount: 2999,
        settlecount: 750,
        clock_dividers: 0x2001,
        idrive: 15,
        clock: kiseki_proto::EddyProbeClock::External,
        deglitch: 5,
        sample_offset_ticks: 25,
        stale_ticks: 1400,
        far_status: 0,
    }
}

impl Rig<true, true> {
    fn eddy_holds(&self) -> bool {
        self.l.eddy_probe_holds_dma(&self.hal)
    }
    /// Send the eddy probe's configuration: `Err` if refused at once.
    fn eddy_configure(&mut self) -> Result<(), EddyProbeError> {
        let mut o = self.send(EddyProbeConfigEp::REQ_ID, &eddy_cfg());
        if let Some(r) = o
            .take::<EddyProbeConfigResult>(EddyProbeConfigEp::RESP_ID)
            .pop()
        {
            return r.map(|_| ());
        }
        assert!(self.l.take_eddy_probe_job().is_some());
        let mut o = Out::default();
        let id = EddyProbeChipId {
            manufacturer: 0x5449,
            device: 0x3055,
        };
        self.l.finish_eddy_probe_job(Ok(id), &mut o);
        o.take::<EddyProbeConfigResult>(EddyProbeConfigEp::RESP_ID)
            .remove(0)
            .map(|_| ())
    }
    fn eddy_stream(&mut self, decimate: u16) -> EddyProbeStreamResult {
        self.reply(
            EddyProbeStreamEp::REQ_ID,
            &EddyProbeStream {
                eddy_probe: 0,
                decimate,
            },
        )
    }
    fn accel_configure(&mut self) -> AccelConfigResult {
        let mut o = self.send(AccelConfigEp::REQ_ID, &cfg());
        if let Some(r) = o.take::<AccelConfigResult>(AccelConfigEp::RESP_ID).pop() {
            return r;
        }
        assert!(self.l.take_accel_job(&mut self.hal).is_some());
        let mut o = Out::default();
        self.l
            .finish_accel_job(&mut self.hal, Ok(AccelChipId { devid: 0xE5 }), &mut o);
        o.take::<AccelConfigResult>(AccelConfigEp::RESP_ID)
            .remove(0)
    }
}

#[test]
fn a_device_without_the_sharing_lets_the_eddy_probe_always_sample() {
    let r = rig::<true>(1);
    assert!(r.l.eddy_probe_holds_dma(&r.hal));
}

#[test]
fn shared_dma_the_idle_eddy_probe_holds_nothing_and_the_accelerometer_runs() {
    let mut r = shared();
    assert!(!r.eddy_holds(), "nothing at boot");
    // Configured but not streaming: it releases the channels (the
    // bring-up configuration does not lock the accelerometer out).
    r.eddy_configure().unwrap();
    assert!(!r.eddy_holds());
    assert_eq!(r.accel_configure(), Ok(AccelChipId { devid: 0xE5 }));
    assert_eq!(r.stream(true), Ok(()));
    // The accelerometer holds them: the eddy probe's stream and its
    // configuration are refused naming it; a stream stop never is.
    assert_eq!(r.eddy_stream(4), Err(EddyProbeError::AccelActive));
    assert_eq!(r.eddy_configure(), Err(EddyProbeError::AccelActive));
    assert_eq!(r.eddy_stream(0), Ok(()));
    assert!(!r.eddy_holds());
    // Stopped: the eddy probe may stream again.
    assert_eq!(r.stream(false), Ok(()));
    assert_eq!(r.eddy_stream(4), Ok(()));
    assert!(r.eddy_holds());
}

#[test]
fn shared_dma_an_eddy_stream_refuses_the_accelerometer_until_it_stops() {
    let mut r = shared();
    r.eddy_configure().unwrap();
    assert_eq!(r.accel_configure(), Ok(AccelChipId { devid: 0xE5 }));
    assert_eq!(r.eddy_stream(4), Ok(()));
    assert!(r.eddy_holds());
    assert_eq!(r.stream(true), Err(AccelError::EddyProbeActive));
    assert_eq!(r.accel_configure(), Err(AccelError::EddyProbeActive));
    // Changing the decimation of the running stream is no new activation.
    assert_eq!(r.eddy_stream(8), Ok(()));
    assert_eq!(r.eddy_stream(0), Ok(()));
    assert!(!r.eddy_holds());
    assert_eq!(r.stream(true), Ok(()));
}

#[test]
fn shared_dma_a_pending_job_of_either_holds_the_channels() {
    let mut r = shared();
    // The eddy probe's job, not yet finished.
    let mut o = r.send(EddyProbeConfigEp::REQ_ID, &eddy_cfg());
    assert!(
        o.take::<EddyProbeConfigResult>(EddyProbeConfigEp::RESP_ID)
            .is_empty()
    );
    assert!(r.eddy_holds());
    assert_eq!(r.accel_configure(), Err(AccelError::EddyProbeActive));
    assert!(r.l.take_eddy_probe_job().is_some());
    r.l.finish_eddy_probe_job(Err(EddyProbeError::NoChip), &mut o);
    assert!(!r.eddy_holds());
    // The accelerometer's job, not yet finished.
    let mut o = r.send(AccelConfigEp::REQ_ID, &cfg());
    assert!(
        o.take::<AccelConfigResult>(AccelConfigEp::RESP_ID)
            .is_empty()
    );
    assert_eq!(r.eddy_stream(4), Err(EddyProbeError::AccelActive));
    assert_eq!(r.eddy_configure(), Err(EddyProbeError::AccelActive));
}

#[test]
fn shared_dma_host_loss_ends_the_eddy_stream_and_its_hold() {
    let mut r = shared();
    r.eddy_configure().unwrap();
    assert_eq!(r.eddy_stream(4), Ok(()));
    assert!(r.eddy_holds());
    r.l.host_link_lost(&mut r.hal);
    assert!(!r.eddy_holds());
    assert_eq!(r.accel_configure(), Ok(AccelChipId { devid: 0xE5 }));
}

/// K-553 review 1: the host-loss timer expiring ends the eddy stream as it
/// ends the accelerometer's; it never holds the channels again when the
/// host is heard, so both sensors never hold them at once.
#[test]
fn shared_dma_host_expiry_ends_the_eddy_stream_and_both_never_hold() {
    let mut r = shared();
    r.eddy_configure().unwrap();
    assert_eq!(r.eddy_stream(4), Ok(()));
    assert!(r.eddy_holds());
    r.run((HOST_TIMEOUT_DEFAULT_MS + 100) * 10);
    // Until L's chore slot runs, the stream still holds: refused, not shared.
    assert!(r.eddy_holds());
    assert_eq!(r.accel_configure(), Err(AccelError::EddyProbeActive));
    assert!(r.flush().is_empty());
    assert!(!r.eddy_holds(), "expiry ends the eddy stream");
    assert_eq!(r.accel_configure(), Ok(AccelChipId { devid: 0xE5 }));
    assert_eq!(r.stream(true), Ok(()));
    // The host is heard again (H takes it in on its next run).
    r.run(MT);
    assert!(r.l.accel_run(&mut r.hal, 0).is_some());
    assert!(!r.eddy_holds(), "the old eddy stream holds nothing");
    // Restarting the eddy stream is a new activation: refused.
    assert_eq!(r.eddy_stream(1), Err(EddyProbeError::AccelActive));
    assert!(!r.eddy_holds());
}

#[test]
fn shared_dma_an_armed_eddy_trigger_holds_the_channels() {
    let mut r = shared();
    r.eddy_configure().unwrap();
    assert_eq!(r.eddy_stream(4), Ok(()));
    // A fresh sample far below the threshold, then the arming.
    let now = r.hal.now;
    r.l.eddy_probe_sample(0, now, EddyProbeReading::Data(1000));
    let g = GroupRef { group: 0, seq: 1 };
    let _ = r.send(
        MotorEnableEp::REQ_ID,
        &MotorEnable {
            motor: 0,
            enable: true,
        },
    );
    r.run(MT);
    let _ = r.send(
        GroupJoinEp::REQ_ID,
        &GroupJoin {
            group: g,
            motors: 1,
            keepalive_ticks: 0,
        },
    );
    r.run(MT);
    let now = r.hal.now;
    r.l.eddy_probe_sample(0, now, EddyProbeReading::Data(1000));
    let mut o = r.send(
        TriggerArmEp::REQ_ID,
        &TriggerArm {
            group: g,
            condition: TriggerCondition::EddyProbe {
                eddy_probe: 0,
                above: true,
                threshold: 1 << 20,
                count: 2,
            },
            alive_ticks: 0,
        },
    );
    r.hal.now = r.hal.now.wrapping_add(MT);
    r.m.tick(&mut r.hal);
    r.pump(&mut o);
    let a: Vec<ArmResult> = o.take(TriggerArmEp::RESP_ID);
    assert!(matches!(a.as_slice(), [Ok(_)]), "{a:?}");
    // The stream off: the armed trigger still holds the channels.
    assert_eq!(r.eddy_stream(0), Ok(()));
    assert!(r.eddy_holds());
    assert_eq!(r.accel_configure(), Err(AccelError::EddyProbeActive));
}

/// K-553 delta review D1: an eddy stream the returning host starts before H
/// clears the expiry is not ended by L's next chore pass.
#[test]
fn shared_dma_an_eddy_stream_started_after_expiry_is_kept() {
    let mut r = shared();
    r.eddy_configure().unwrap();
    r.eddy_stream(4).unwrap();
    assert!(r.eddy_holds());
    r.run((HOST_TIMEOUT_DEFAULT_MS + 100) * 10);
    let _ = r.flush();
    assert!(!r.eddy_holds(), "ended by the expiry");
    // The host comes back with an eddy stream start (L hears it), before H runs.
    r.eddy_stream(4).unwrap();
    let _ = r.flush();
    assert!(r.eddy_holds(), "kept: L's chore ran before H");
    r.run(MT);
    assert!(r.eddy_holds(), "kept after H ran");
}
