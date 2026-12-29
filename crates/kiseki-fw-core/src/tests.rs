// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

extern crate std;
use super::*;
use kiseki_motion_eval::ONE;

const BUF: usize = 255;
const P1: i128 = ONE as i128;
use std::vec::Vec;

#[derive(Default, Debug)]
pub(crate) struct Mock {
    pub(crate) now: Tick,
    toggles: Vec<(u8, Tick)>,
    pub(crate) steps: [i64; 4],
    /// Buffered like the STM32 HAL: only `flush_steps` moves them to
    /// `steps`, so every test also checks that poll flushes.
    pending: [i64; 4],
    /// `Clock::tick_time` when set (the firmware's scheduled tick time);
    /// `None`: the default, `now`.
    pub(crate) tick_at: Option<Tick>,
}

impl Clock for Mock {
    fn now(&self) -> Tick {
        self.now
    }
    fn tick_time(&self) -> Tick {
        self.tick_at.unwrap_or(self.now)
    }
}
impl Pins for Mock {
    fn pin_count(&self) -> u8 {
        4
    }
    fn toggle(&mut self, pin: u8) {
        self.toggles.push((pin, self.now));
    }
}
impl StepOutput for Mock {
    fn step(&mut self, motor: u8, steps: i32) {
        self.pending[usize::from(motor)] += i64::from(steps);
    }
    fn flush_steps(&mut self) {
        for (s, p) in self.steps.iter_mut().zip(self.pending.iter_mut()) {
            *s += core::mem::take(p);
        }
    }
}
impl DeviceIdentity for Mock {
    fn image_id(&self) -> kiseki_proto::ImageId {
        kiseki_proto::ImageId::from_u32(MOCK_IMAGE_ID)
    }
}

/// The image id the mock board reports (K-475).
const MOCK_IMAGE_ID: u32 = 0x0a0b_0c0d;
impl crate::EddyProbes for Mock {}
impl crate::LoadCells for Mock {}
impl crate::Leds for Mock {}
impl crate::Accelerometers for Mock {}
impl Thermal for Mock {}
impl Sensors for Mock {
    const SENSORS: bool = true;
    fn sensor_count(&self) -> u8 {
        1
    }
    fn read(&mut self, _s: u8) -> u16 {
        self.now as u16
    }
}

pub(crate) struct Out(pub(crate) Vec<Vec<u8>>, [u8; BUF]);
impl Default for Out {
    fn default() -> Self {
        Self(Vec::new(), [0; BUF])
    }
}
impl Outbox for Out {
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull> {
        Ok(&mut self.1)
    }
    fn commit(&mut self, len: usize) {
        self.0.push(self.1[..len].to_vec());
    }
}

impl Out {
    /// All enqueue-family responses, in order.
    pub(crate) fn acks(&mut self) -> Vec<EnqueueResult> {
        let keys = [Enqueue::RESP_ID, EnqueueEnd::RESP_ID, StartStream::RESP_ID];
        let mut r = Vec::new();
        self.0.retain(|m| {
            let (h, b) = split(m).unwrap();
            if keys.contains(&h.key) {
                r.push(decode::<EnqueueResult>(b).unwrap());
                false
            } else {
                true
            }
        });
        r
    }

    pub(crate) fn take<T: for<'a> serde::Deserialize<'a>>(&mut self, key: WireKey) -> Vec<T> {
        let mut r = Vec::new();
        self.0.retain(|m| {
            let (h, b) = split(m).unwrap();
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

pub(crate) type Dev = Device<Mock, 2, 4, 4>;

/// A device with every motor enabled (streams need an enabled driver).
pub(crate) fn dev() -> Dev {
    let mut d: Dev = Device::new(
        Mock::default(),
        Config {
            board_hash: 0,
            link: LinkKind::Virtual,
            tick_rate_hz: 1_000_000,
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
    for motor in 0..2 {
        d.motor_enable(MotorEnable {
            motor,
            enable: true,
        })
        .unwrap();
    }
    d
}

pub(crate) fn req<T: Serialize>(d: &mut Dev, out: &mut Out, key: WireKey, body: &T) {
    let mut buf = [0u8; BUF];
    let n = encode(&mut buf, key, 1, body).unwrap();
    d.handle(&buf[..n], out);
}

/// Test-side stream position of a segment (selects the endpoint).
#[derive(Clone, Copy, Debug)]
pub(crate) enum StreamMark {
    Mid,
    End,
    Start(Tick),
    StartEnd(Tick),
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Seg {
    pub(crate) motor: u8,
    seq: u8,
    mark: StreamMark,
    pub(crate) segment: WireSegment,
}

/// A constant-velocity segment; `d1` in internal (Q.55) units.
pub(crate) fn seg(seq: u8, mark: StreamMark, duration: u32, d1: i64) -> Seg {
    let w = kiseki_motion_eval::Segment::from_internal(duration, d1, 0, 0);
    Seg {
        motor: 0,
        seq,
        mark,
        segment: WireSegment {
            duration,
            d1: w.d1,
            d2: 0,
            d3: 0,
        },
    }
}

/// Send a segment on the endpoint its mark selects (responses are
/// collected, in order, by `Out::acks`).
pub(crate) fn enq(d: &mut Dev, out: &mut Out, s: &Seg) {
    let body = EnqueueSegment {
        motor: s.motor,
        seq: s.seq,
        segment: s.segment,
    };
    let start = |start, end| StreamStart {
        motor: s.motor,
        seq: s.seq,
        start,
        end,
        segment: s.segment,
    };
    match s.mark {
        StreamMark::Mid => req(d, out, Enqueue::REQ_ID, &body),
        StreamMark::End => req(d, out, EnqueueEnd::REQ_ID, &body),
        StreamMark::Start(t) => req(d, out, StartStream::REQ_ID, &start(t, false)),
        StreamMark::StartEnd(t) => req(d, out, StartStream::REQ_ID, &start(t, true)),
    }
}

fn advance(d: &mut Dev, out: &mut Out, to: Tick) {
    while d.hal().now != to {
        d.hal_mut().now = d.hal().now.wrapping_add(1);
        d.tick(out);
    }
}

#[test]
fn identify_and_clock() {
    let mut d = dev();
    let mut o = Out::default();
    d.hal_mut().now = 1234;
    req(&mut d, &mut o, Identify::REQ_ID, &());
    req(&mut d, &mut o, Describe::REQ_ID, &());
    req(&mut d, &mut o, GetClock::REQ_ID, &());
    let id: Vec<kiseki_proto::Identity> = o.take(Identify::RESP_ID);
    assert_eq!(id[0].schema_hash, SCHEMA_HASH);
    assert_eq!(id[0].protocol_version, PROTOCOL_VERSION);
    // The mock has no UID: the default id.
    assert_eq!(id[0].device_id.as_str(), "unset");
    assert_eq!(id[0].firmware.as_str(), env!("CARGO_PKG_VERSION"));
    let info: Vec<DeviceInfo> = o.take(Describe::RESP_ID);
    assert_eq!(info[0].schema_hash, SCHEMA_HASH);
    assert_eq!(info[0].caps.queue_depth, 4);
    assert_eq!(info[0].caps.motors, 2);
    let c: Vec<ClockSample> = o.take(GetClock::RESP_ID);
    assert_eq!(c[0].tick, 1234);
    // The frozen chip id (K-924): describe's uid_hash, 0 without a UID.
    req(&mut d, &mut o, ChipIdEp::REQ_ID, &());
    let c: Vec<kiseki_proto::ChipId> = o.take(ChipIdEp::RESP_ID);
    assert_eq!(c[0].uid_hash, info[0].uid_hash);
    assert_eq!(c[0].uid_hash, 0);
}

#[test]
fn unknown_and_garbage() {
    let mut d = dev();
    let mut o = Out::default();
    req(&mut d, &mut o, FaultTopic::TOPIC_ID, &());
    let e: Vec<WireError> = o.take(ERROR_KEY);
    assert_eq!(e, [WireError::UnknownKey]);
    d.handle(&[], &mut o);
    d.handle(&[0xff, 0xff], &mut o);
    // Truncated body for Enqueue
    let mut buf = [0u8; 8];
    let n = encode(&mut buf, StartStream::REQ_ID, 0, &0u8).unwrap();
    d.handle(&buf[..n], &mut o);
    let e: Vec<WireError> = o.take(ERROR_KEY);
    assert_eq!(e, [WireError::DeserFailed]);
    assert!(d.counters().bad_messages >= 3);
}

#[test]
fn pin_toggle_scheduled() {
    let mut d = dev();
    let mut o = Out::default();
    d.hal_mut().now = 100;
    req(
        &mut d,
        &mut o,
        ScheduleToggleEp::REQ_ID,
        &ScheduleToggle { pin: 2, tick: 150 },
    );
    req(
        &mut d,
        &mut o,
        ScheduleToggleEp::REQ_ID,
        &ScheduleToggle { pin: 9, tick: 150 },
    );
    req(
        &mut d,
        &mut o,
        ScheduleToggleEp::REQ_ID,
        &ScheduleToggle { pin: 1, tick: 50 },
    );
    let r: Vec<ToggleResult> = o.take(ScheduleToggleEp::RESP_ID);
    assert_eq!(r, [Ok(()), Err(PinError::NoSuchPin), Err(PinError::InPast)]);
    advance(&mut d, &mut o, 149);
    assert!(d.hal().toggles.is_empty());
    advance(&mut d, &mut o, 150);
    assert_eq!(d.hal().toggles, [(2, 150)]);
}

/// The pin gate (`pins_due`): every toggle fires on the first tick with
/// `tick_diff(now, t) >= 0`, exactly as a scan of every slot on every tick
/// would, across the u32 wrap of the tick counter, with slots armed for the
/// current tick (due before the fast path reads the clock again), several
/// slots in any order, re-arming after a fire and clears by halt.
#[test]
fn pin_gate_fires_on_the_scan_tick() {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for round in 0..200u32 {
        let mut d = dev();
        let mut o = Out::default();
        // Start just below the wrap in most rounds.
        let base: Tick = if round % 4 == 0 {
            1000
        } else {
            u32::MAX - (rnd() % 300) as u32
        };
        d.hal_mut().now = base;
        let mut expect: Vec<(u8, Tick)> = Vec::new();
        let mut armed: Vec<(u8, Tick)> = Vec::new();
        for step in 0..600u32 {
            let now = d.hal().now;
            if rnd() % 5 == 0 && armed.len() < 4 {
                // 0: due on this very tick (armed in the past by the time
                // the fast path compares).
                let t = now.wrapping_add((rnd() % 40) as u32);
                let pin = (rnd() % 4) as u8;
                req(
                    &mut d,
                    &mut o,
                    ScheduleToggleEp::REQ_ID,
                    &ScheduleToggle { pin, tick: t },
                );
                armed.push((pin, t));
            }
            if step % 97 == 96 && rnd() % 2 == 0 {
                d.halt();
                armed.clear();
            }
            let next = now.wrapping_add(1);
            d.hal_mut().now = next;
            d.tick(&mut o);
            armed.retain(|&(pin, t)| {
                if tick_diff(next, t) >= 0 {
                    expect.push((pin, next));
                    false
                } else {
                    true
                }
            });
        }
        let r: Vec<ToggleResult> = o.take(ScheduleToggleEp::RESP_ID);
        assert!(r.iter().all(Result::is_ok), "{r:?}");
        let mut got = d.hal().toggles.clone();
        got.sort();
        expect.sort();
        assert_eq!(got, expect, "round {round}");
    }
}

#[test]
fn pin_schedule_full() {
    let mut d = dev();
    let mut o = Out::default();
    for _ in 0..5 {
        req(
            &mut d,
            &mut o,
            ScheduleToggleEp::REQ_ID,
            &ScheduleToggle { pin: 0, tick: 10 },
        );
    }
    let r: Vec<ToggleResult> = o.take(ScheduleToggleEp::RESP_ID);
    assert_eq!(r[4], Err(PinError::ScheduleFull));
}

/// Defensive check at segment start: an entry whose check word is not the
/// motor's position is not loaded; the motor stops with `PositionMismatch`.
#[test]
fn segment_prepared_elsewhere_faults_at_start() {
    let mut d = dev();
    let mut o = Out::default();
    enq(&mut d, &mut o, &seg(0, StreamMark::Start(100), 10, ONE / 2));
    let epoch = d.shared().epoch_for_test(0);
    assert!(d.sh.link().push_seg(
        0,
        Queued {
            epoch,
            seq: 1,
            at: 0xdead,
            ..Queued::default()
        }
    ));
    advance(&mut d, &mut o, 100 + 30 * 10);
    let f = d.fault().expect("fault");
    assert_eq!(f.code, FaultCode::PositionMismatch);
    assert_eq!(f.source, FaultSource::Motor(0));
    assert_eq!(f.detail, 1);
    // The first segment ran in full, the second not at all.
    assert_eq!(d.hal().steps[0], 5);
    assert!(!d.motor_busy(0));
}

/// The evaluator's check word is `pos_check` of its position (negative
/// positions and fractions included): L's word and M's compare alike.
#[test]
fn position_check_matches_pos_check() {
    let mut x = 0x2545_f491_4f6c_dd1du64;
    for k in 0..10_000u32 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let lim = kiseki_motion_eval::POSITION_LIMIT;
        let p = (i128::from(x as i64) << (k % 64)) % lim;
        let e = kiseki_motion_eval::Evaluator::new(p);
        assert_eq!(e.position(), p);
        assert_eq!(e.position_check(), crate::pos_check(p), "{p}");
    }
}

/// Steps per motion tick of motor 0 for a stream starting at 105 (phase 5
/// on a 10-tick grid, one step per sample), ticks entered at 100, 110, ...
/// with `now` read `jitter[k % 4]` after the grid time (the intake before
/// the motion pass); with `scheduled` the HAL reports the grid time as
/// `tick_time`.
fn steps_per_tick(scheduled: bool, jitter: [u32; 4]) -> Vec<i64> {
    let mut d = dev();
    let mut o = Out::default();
    enq(&mut d, &mut o, &seg(0, StreamMark::Start(105), 40, ONE));
    enq(&mut d, &mut o, &seg(1, StreamMark::End, 10, 0));
    let mut per = Vec::new();
    for k in 0..60u32 {
        let grid = 100 + 10 * k;
        d.hal_mut().now = grid + jitter[(k % 4) as usize];
        d.hal_mut().tick_at = scheduled.then_some(grid);
        let before = d.hal().steps[0];
        d.tick(&mut o);
        per.push(d.hal().steps[0] - before);
    }
    assert!(d.fault().is_none());
    assert_eq!(d.hal().steps[0], 40);
    per
}

/// ksk-dphk: with `now` jittering across a sample's phase, deciding due
/// samples against `now` defers a sample and doubles up on the next tick;
/// against the scheduled tick time every tick plays exactly one sample,
/// whatever the jitter.
#[test]
fn due_samples_follow_the_scheduled_tick_time() {
    let jitter = [0, 7, 2, 9];
    let by_now = steps_per_tick(false, jitter);
    assert!(by_now.contains(&2), "the mechanism: {by_now:?}");
    for j in [[0; 4], jitter, [9; 4], [4, 6, 4, 6]] {
        let per = steps_per_tick(true, j);
        assert!(per.iter().all(|s| *s <= 1), "{j:?}: {per:?}");
        // First sample (105) plays at the tick of 110, then one per tick.
        let first = per.iter().position(|s| *s == 1).unwrap();
        assert_eq!(first, 1);
        assert!(per[1..41].iter().all(|s| *s == 1), "{j:?}: {per:?}");
    }
}

#[test]
fn motion_runs_and_credit() {
    let mut d = dev();
    let mut o = Out::default();
    enq(&mut d, &mut o, &seg(0, StreamMark::Start(100), 10, ONE / 2));
    enq(&mut d, &mut o, &seg(1, StreamMark::End, 10, 0));
    let acks: Vec<EnqueueResult> = o.acks();
    assert_eq!(
        acks[0],
        Ok(EnqueueAck {
            free: 3,
            completed: 0
        })
    );
    assert_eq!(
        acks[1],
        Ok(EnqueueAck {
            free: 2,
            completed: 0
        })
    );
    advance(&mut d, &mut o, 100 + 20 * 10);
    assert_eq!(d.hal().steps[0], 5);
    assert!(d.fault().is_none());
    let credits: Vec<Credit> = o.take(CreditTopic::TOPIC_ID);
    assert_eq!(credits.last().unwrap().completed, 2);
    assert_eq!(credits.last().unwrap().free, 4);
    req(&mut d, &mut o, Position::REQ_ID, &GetPosition { motor: 0 });
    let p: Vec<PositionResult> = o.take(Position::RESP_ID);
    let p = p[0].unwrap();
    assert_eq!(p.position, 5 * P1);
    assert_eq!(p.stream_ticks, 20);
    assert_eq!(p.last_completed_seq, Some(1));
    assert!(!p.moving);
}

#[test]
fn queue_full_and_bad_start() {
    let mut d = dev();
    let mut o = Out::default();
    enq(&mut d, &mut o, &seg(0, StreamMark::Mid, 10, 0));
    for s in 0..5 {
        let mark = if s == 0 {
            StreamMark::Start(10)
        } else {
            StreamMark::Mid
        };
        enq(&mut d, &mut o, &seg(s, mark, 10, 0));
    }
    enq(&mut d, &mut o, &seg(4, StreamMark::Start(10), 10, 0));
    let r: Vec<EnqueueResult> = o.acks();
    assert_eq!(r[0], Err(EnqueueError::BadStart));
    assert!(r[1..5].iter().all(Result::is_ok));
    assert_eq!(r[5], Err(EnqueueError::QueueFull));
    assert_eq!(r[6], Err(EnqueueError::BadStart));
    assert!(d.fault().is_none());
}

#[test]
fn underrun_faults_and_stops() {
    let mut d = dev();
    let mut o = Out::default();
    enq(&mut d, &mut o, &seg(0, StreamMark::Start(10), 5, ONE));
    let _ = o.acks();
    advance(&mut d, &mut o, 10 + 5 * 10);
    let f: Vec<Fault> = o.take(FaultTopic::TOPIC_ID);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].code, FaultCode::QueueUnderrun);
    assert_eq!(f[0].severity, Severity::StopMotion);
    assert_eq!(f[0].source, FaultSource::Motor(0));
    assert!(d.fault().is_some());
    enq(&mut d, &mut o, &seg(1, StreamMark::Mid, 5, ONE));
    let r: Vec<EnqueueResult> = o.acks();
    assert_eq!(r[0], Err(EnqueueError::Faulted));
    // Halt stops but does not clear the fault.
    req(&mut d, &mut o, HaltEp::REQ_ID, &Halt);
    assert!(d.fault().is_some());
    let now = d.hal().now;
    enq(
        &mut d,
        &mut o,
        &seg(77, StreamMark::StartEnd(now + 5), 5, 0),
    );
    let r: Vec<EnqueueResult> = o.acks();
    assert_eq!(r[0], Err(EnqueueError::Faulted));
    // ClearFault re-arms and reports what was cleared.
    req(&mut d, &mut o, ClearFaultEp::REQ_ID, &ClearFault);
    let c: Vec<ClearFaultAck> = o.take(ClearFaultEp::RESP_ID);
    assert_eq!(c[0].cleared.map(|f| f.code), Some(FaultCode::QueueUnderrun));
    assert!(d.fault().is_none());
    req(&mut d, &mut o, ClearFaultEp::REQ_ID, &ClearFault);
    let c: Vec<ClearFaultAck> = o.take(ClearFaultEp::RESP_ID);
    assert_eq!(c[0].cleared, None);
    // After a fault any seq is accepted with a fresh start.
    enq(
        &mut d,
        &mut o,
        &seg(77, StreamMark::StartEnd(now + 5), 5, 0),
    );
    let r: Vec<EnqueueResult> = o.acks();
    assert!(r[0].is_ok());
}

#[test]
fn a_sequence_gap_refuses_and_runs_on() {
    let mut d = dev();
    let mut o = Out::default();
    let gap = |expected, got| Err(EnqueueError::SequenceGap { expected, got });
    let mut o2 = Out::default();
    // One step per tick, then segments at rest.
    let one = kiseki_motion_eval::ONE;
    enq(&mut d, &mut o, &seg(0, StreamMark::Start(10), 20, one));
    // 1 is lost: 2 and the end behind it are refused, however often, and
    // so is 0 again.
    enq(&mut d, &mut o, &seg(2, StreamMark::Mid, 20, 0));
    enq(&mut d, &mut o, &seg(3, StreamMark::End, 20, 0));
    enq(&mut d, &mut o, &seg(0, StreamMark::Mid, 20, 0));
    let r: Vec<EnqueueResult> = o.acks();
    assert_eq!(r[1..], [gap(1, 2), gap(1, 3), gap(1, 0)]);
    // The queue runs on meanwhile.
    advance(&mut d, &mut o, 20);
    assert!(d.hal().steps[0] > 0);
    // 1 to 3 again: each is taken once.
    enq(&mut d, &mut o2, &seg(1, StreamMark::Mid, 20, 0));
    enq(&mut d, &mut o2, &seg(1, StreamMark::Mid, 20, 0));
    enq(&mut d, &mut o2, &seg(2, StreamMark::Mid, 20, 0));
    enq(&mut d, &mut o2, &seg(3, StreamMark::End, 20, 0));
    // The stream is closed: its end again is refused as one it has.
    enq(&mut d, &mut o2, &seg(3, StreamMark::End, 20, 0));
    let r: Vec<EnqueueResult> = o2.acks();
    assert!(r[0].is_ok() && r[2].is_ok() && r[3].is_ok(), "{r:?}");
    assert_eq!([r[1], r[4]], [gap(2, 1), gap(4, 3)]);
    advance(&mut d, &mut o, 200);
    assert_eq!(d.hal().steps[0], 20);
    // Also once it has run.
    let mut o3 = Out::default();
    enq(&mut d, &mut o3, &seg(3, StreamMark::End, 20, 0));
    assert_eq!(o3.acks(), [gap(4, 3)]);
    for o in [&mut o, &mut o2, &mut o3] {
        assert_eq!(o.take::<Fault>(FaultTopic::TOPIC_ID), []);
    }
}

/// The segment sent again comes too late: the queue runs dry, and that is
/// the fault.
#[test]
fn a_gap_not_filled_ends_in_an_underrun() {
    let mut d = dev();
    let mut o = Out::default();
    enq(&mut d, &mut o, &seg(0, StreamMark::Start(10), 5, 0));
    enq(&mut d, &mut o, &seg(2, StreamMark::End, 5, 0));
    advance(&mut d, &mut o, 200);
    let f: Vec<Fault> = o.take(FaultTopic::TOPIC_ID);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].code, FaultCode::QueueUnderrun);
    enq(&mut d, &mut o, &seg(1, StreamMark::Mid, 5, 0));
    assert_eq!(o.acks().last(), Some(&Err(EnqueueError::Faulted)));
}

#[test]
fn halt_discards_queue_keeps_position() {
    let mut d = dev();
    let mut o = Out::default();
    enq(&mut d, &mut o, &seg(0, StreamMark::Start(0), 100, ONE));
    advance(&mut d, &mut o, 95);
    req(&mut d, &mut o, HaltEp::REQ_ID, &Halt);
    advance(&mut d, &mut o, 500);
    assert_eq!(d.hal().steps[0], 10);
    req(&mut d, &mut o, Position::REQ_ID, &GetPosition { motor: 0 });
    let p: Vec<PositionResult> = o.take(Position::RESP_ID);
    assert_eq!(p[0].unwrap().position, 10 * P1);
    assert!(o.take::<Fault>(FaultTopic::TOPIC_ID).is_empty());
    assert!(d.fault().is_none());
}

#[test]
fn bad_segments_rejected() {
    let mut d = dev();
    let mut o = Out::default();
    let mut s = seg(0, StreamMark::Start(10), 0, 0);
    enq(&mut d, &mut o, &s);
    s.segment = WireSegment {
        duration: 10,
        d1: i64::MAX,
        d2: 0,
        d3: 0,
    };
    enq(&mut d, &mut o, &s);
    s.motor = 7;
    enq(&mut d, &mut o, &s);
    d.hal_mut().now = 100;
    let s2 = seg(0, StreamMark::Start(50), 10, 0);
    enq(&mut d, &mut o, &s2);
    let r: Vec<EnqueueResult> = o.acks();
    assert_eq!(
        r,
        [
            Err(EnqueueError::BadSegment),
            Err(EnqueueError::BadSegment),
            Err(EnqueueError::NoSuchMotor),
            Err(EnqueueError::StartInPast)
        ]
    );
}

#[test]
fn sensor_batches() {
    let mut d = dev();
    let mut o = Out::default();
    // One read per sensors slot (8 motion ticks of 10 device ticks): a
    // shorter interval is refused, never served with invented samples.
    for (sensor, interval_ticks) in [(0, 79), (0, 80), (1, 80)] {
        req(
            &mut d,
            &mut o,
            ConfigureSensor::REQ_ID,
            &SensorConfig {
                sensor,
                interval_ticks,
            },
        );
    }
    let r: Vec<SensorResult> = o.take(ConfigureSensor::RESP_ID);
    assert_eq!(
        r,
        [
            Err(SensorError::IntervalTooShort { min_ticks: 80 }),
            Ok(()),
            Err(SensorError::NoSuchSensor)
        ]
    );
    let n = SENSOR_BATCH_LEN as u32;
    advance(&mut d, &mut o, 2 * n * 80 + 8);
    let b: Vec<SensorBatch> = o.take(SensorTopic::TOPIC_ID);
    assert_eq!(b.len(), 2);
    assert_eq!(b[0].first_tick, 0);
    assert_eq!(b[1].first_tick, n * 80);
    // The mock reads `now`: every sample is a distinct read taken at the
    // first sensors slot (every 8 `tick`s, here 8 device ticks) at or
    // after its nominal tick.
    for (k, v) in b.iter().flat_map(|b| b.samples).enumerate() {
        let nominal = k as u32 * 80;
        assert!(
            (nominal..nominal + 8).contains(&u32::from(v)),
            "sample {k}: {v}"
        );
    }
}

/// An image with no pin schedule slots (`P` = 0, the firmware sets it when
/// the board has no host pins) has no `kiseki/pin/toggle` handler: the
/// request is an unknown key, like a schedule that is out of slots.
#[test]
fn an_image_without_pin_slots_answers_toggle_as_an_unknown_key() {
    let mut d: Device<Mock, 2, 4, 0> = Device::new(
        Mock::default(),
        Config {
            board_hash: 0,
            link: LinkKind::Virtual,
            tick_rate_hz: 1_000_000,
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
    let mut o = Out::default();
    let mut buf = [0u8; BUF];
    let n = encode(
        &mut buf,
        ScheduleToggleEp::REQ_ID,
        1,
        &ScheduleToggle { pin: 0, tick: 100 },
    )
    .unwrap();
    d.handle(&buf[..n], &mut o);
    assert_eq!(o.0.len(), 1);
    let (h, b) = split(&o.0[0]).unwrap();
    assert!(h.key == ERROR_KEY);
    assert_eq!(decode::<WireError>(b).unwrap(), WireError::UnknownKey);
}

#[test]
fn tick_wraparound() {
    let mut d = dev();
    let mut o = Out::default();
    d.hal_mut().now = u32::MAX - 50;
    enq(
        &mut d,
        &mut o,
        &seg(0, StreamMark::Start(u32::MAX - 20), 10, ONE),
    );
    enq(&mut d, &mut o, &seg(1, StreamMark::End, 1, 0));
    advance(&mut d, &mut o, 200);
    assert_eq!(d.hal().steps[0], 10);
    assert!(d.fault().is_none());
}

#[test]
fn unterminated_stream_at_rest_is_underrun() {
    // Before the End flag existed, running dry at rest was a clean stop.
    let mut d = dev();
    let mut o = Out::default();
    enq(&mut d, &mut o, &seg(0, StreamMark::Start(10), 5, 0));
    advance(&mut d, &mut o, 100);
    let f: Vec<Fault> = o.take(FaultTopic::TOPIC_ID);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].code, FaultCode::QueueUnderrun);
    assert!(d.fault().is_some());
}

#[test]
fn end_flag_is_clean_stop_and_closes_stream() {
    let mut d = dev();
    let mut o = Out::default();
    enq(&mut d, &mut o, &seg(0, StreamMark::Start(10), 5, ONE));
    // End segment that would still be moving: rejected.
    enq(&mut d, &mut o, &seg(1, StreamMark::End, 5, ONE));
    enq(&mut d, &mut o, &seg(1, StreamMark::End, 5, 0));
    // Stream closed: neither Mid nor a new Start until it finishes.
    enq(&mut d, &mut o, &seg(2, StreamMark::Mid, 5, 0));
    enq(&mut d, &mut o, &seg(2, StreamMark::Start(500), 5, 0));
    let r: Vec<EnqueueResult> = o.acks();
    assert!(r[0].is_ok());
    assert_eq!(r[1], Err(EnqueueError::EndNotAtRest));
    assert!(r[2].is_ok());
    assert_eq!(r[3], Err(EnqueueError::BadStart));
    assert_eq!(r[4], Err(EnqueueError::BadStart));
    advance(&mut d, &mut o, 200);
    assert!(o.take::<Fault>(FaultTopic::TOPIC_ID).is_empty());
    assert!(d.fault().is_none());
    assert_eq!(d.hal().steps[0], 5);
    // The next stream needs a start tick again, and continues the seq.
    enq(&mut d, &mut o, &seg(2, StreamMark::End, 5, 0));
    enq(&mut d, &mut o, &seg(2, StreamMark::StartEnd(300), 5, 0));
    let r: Vec<EnqueueResult> = o.acks();
    assert_eq!(r[0], Err(EnqueueError::BadStart));
    assert!(r[1].is_ok());
    advance(&mut d, &mut o, 400);
    assert!(d.fault().is_none());
}

#[test]
fn credit_is_not_per_segment() {
    // Depth 4: host fills the queue, then the device wakes it once two slots
    // came free, and once when the stream ends.
    let mut d = dev();
    let mut o = Out::default();
    for s in 0..4u8 {
        let mark = match s {
            0 => StreamMark::Start(10),
            _ => StreamMark::Mid,
        };
        enq(&mut d, &mut o, &seg(s, mark, 5, 0));
    }
    let acks: Vec<EnqueueResult> = o.acks();
    assert_eq!(acks[3].unwrap().free, 0);
    advance(&mut d, &mut o, 10 + 5 * 10 - 1); // first segment done
    // The first segment was staged out of the ring before the start and
    // the second while the first ran (`MMotor::staged`): two ring slots
    // free, the credit counts the ring alone (review C, minor 7).
    let c: Vec<Credit> = o.take(CreditTopic::TOPIC_ID);
    assert_eq!(c.len(), 1);
    assert_eq!((c[0].free, c[0].completed), (2, 1));
    advance(&mut d, &mut o, 10 + 2 * 5 * 10 - 1); // second done: 3 free
    assert!(o.take::<Credit>(CreditTopic::TOPIC_ID).is_empty());
    enq(&mut d, &mut o, &seg(4, StreamMark::End, 5, 0));
    advance(&mut d, &mut o, 10 + 5 * 5 * 10);
    let c: Vec<Credit> = o.take(CreditTopic::TOPIC_ID);
    // Since the last report (free 2, the ack then free 2 again): the
    // quarter-queue wake-up (ring alone: two more slots free after the
    // fourth segment), then the stream end.
    assert_eq!(c.len(), 2, "{c:?}");
    assert_eq!((c[0].free, c[0].completed), (4, 4));
    assert_eq!((c[1].free, c[1].completed), (4, 5));
    assert!(d.fault().is_none());
}

#[test]
fn identify_reports_link_limit() {
    let mut d = Dev::new(
        Mock::default(),
        Config {
            board_hash: 0,
            link: LinkKind::Virtual,
            tick_rate_hz: 1,
            motion_tick_ticks: 1,
            max_segment_order: 3,
            max_message: 1024,
            max_steps_per_tick: 8,
            bootloader: BootloaderKind::Simulated,
            reset_cause: ResetCause::default(),
            watchdog: false,
            bench: false,
        },
    );
    let mut o = Out::default();
    req(&mut d, &mut o, Describe::REQ_ID, &());
    let info: Vec<DeviceInfo> = o.take(Describe::RESP_ID);
    assert_eq!(info[0].caps.max_message, 1024);
}

#[test]
fn start_resets_sequence_after_clean_stop() {
    let mut d = dev();
    let mut o = Out::default();
    // Two consecutive one-segment streams, both numbered from 0.
    enq(&mut d, &mut o, &seg(0, StreamMark::StartEnd(10), 5, 0));
    advance(&mut d, &mut o, 100);
    enq(&mut d, &mut o, &seg(0, StreamMark::StartEnd(110), 5, 0));
    advance(&mut d, &mut o, 200);
    // Continuing the numbering is just as valid.
    enq(&mut d, &mut o, &seg(1, StreamMark::Start(210), 5, 0));
    enq(&mut d, &mut o, &seg(2, StreamMark::End, 5, 0));
    advance(&mut d, &mut o, 400);
    // After halt, a start with an arbitrary seq is accepted too.
    enq(&mut d, &mut o, &seg(9, StreamMark::Start(410), 50, 0));
    req(&mut d, &mut o, HaltEp::REQ_ID, &Halt);
    enq(&mut d, &mut o, &seg(0, StreamMark::StartEnd(500), 5, 0));
    // Mid-stream the sequence is still enforced.
    enq(&mut d, &mut o, &seg(1, StreamMark::Start(600), 5, 0));
    // A busy-motor start with a wrong seq is rejected the same way, no fault.
    enq(&mut d, &mut o, &seg(42, StreamMark::StartEnd(600), 5, 0));
    enq(&mut d, &mut o, &seg(7, StreamMark::End, 5, 0));
    let r = o.acks();
    assert!(r[..6].iter().all(Result::is_ok), "{r:?}");
    assert_eq!(r[6], Err(EnqueueError::BadStart)); // motor still busy
    assert_eq!(r[7], Err(EnqueueError::BadStart));
    // Refusals only, no fault.
    assert_eq!(o.take::<Fault>(FaultTopic::TOPIC_ID), []);
    assert_eq!(
        r[8],
        Err(EnqueueError::SequenceGap {
            expected: 1,
            got: 7
        })
    );
}

#[test]
fn end_segment_within_tolerance_is_accepted() {
    use kiseki_motion_eval::{END_D1_TOLERANCE, FRAC_BITS, d1_frac_bits};
    let mut d = dev();
    let mut o = Out::default();
    // Residual next delta of exactly the tolerance, and one wire unit above.
    // seg() takes internal units; one wire quantum for 4 ticks:
    let quantum = 1i64 << (FRAC_BITS - d1_frac_bits(4));
    let tol = END_D1_TOLERANCE;
    enq(
        &mut d,
        &mut o,
        &seg(0, StreamMark::StartEnd(10), 4, tol + quantum),
    );
    enq(&mut d, &mut o, &seg(0, StreamMark::StartEnd(10), 4, tol));
    let r = o.acks();
    assert_eq!(r[0], Err(EnqueueError::EndNotAtRest));
    assert!(r[1].is_ok());
    advance(&mut d, &mut o, 100);
    assert!(d.fault().is_none());
    req(&mut d, &mut o, Position::REQ_ID, &GetPosition { motor: 0 });
    let p: Vec<PositionResult> = o.take(Position::RESP_ID);
    let p = p[0].unwrap();
    assert!(!p.moving);
    // Position after the 4 samples is kept; the residual velocity is dropped.
    assert_eq!(p.position, 4 * i128::from(END_D1_TOLERANCE));
    advance(&mut d, &mut o, 1000);
    req(&mut d, &mut o, Position::REQ_ID, &GetPosition { motor: 0 });
    let p2: Vec<PositionResult> = o.take(Position::RESP_ID);
    assert_eq!(p2[0].unwrap().position, p.position);
}

/// Outbox that refuses everything.
struct FullOut;
impl Outbox for FullOut {
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull> {
        Err(OutboxFull)
    }
    fn commit(&mut self, _len: usize) {}
}

#[test]
fn credit_retried_when_outbox_full() {
    let mut d = dev();
    let mut o = Out::default();
    enq(&mut d, &mut o, &seg(0, StreamMark::StartEnd(10), 5, 0));
    let _ = o.acks();
    // Stream ends while the outbox is full: the stream-end Credit is kept.
    while d.hal().now != 100 {
        d.hal_mut().now += 1;
        d.poll(&mut FullOut);
    }
    assert!(d.counters().tx_dropped > 0);
    d.poll(&mut o);
    let c: Vec<Credit> = o.take(CreditTopic::TOPIC_ID);
    assert_eq!(c.len(), 1);
    assert_eq!((c[0].free, c[0].completed), (4, 1));
    d.poll(&mut o);
    assert!(o.take::<Credit>(CreditTopic::TOPIC_ID).is_empty());
}

/// A bounded outbox as the firmware's: `cap` datagrams, topics refused
/// while no more than [`REPLY_RESERVE`] are free.
struct Bounded(Out, usize);
impl Outbox for Bounded {
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull> {
        if self.0.0.len() >= self.1 {
            return Err(OutboxFull);
        }
        self.0.grant()
    }
    fn grant_topic(&mut self) -> Result<&mut [u8], OutboxFull> {
        if self.0.0.len() + REPLY_RESERVE >= self.1 {
            return Err(OutboxFull);
        }
        self.0.grant()
    }
    fn commit(&mut self, len: usize) {
        self.0.commit(len);
    }
}

/// The transmit guarantee (ksk-t9n3, hardware 2026-11-29): topics never
/// take the reply reserve, so a request handled with a free slot gets its
/// reply; a Credit or fault record the outbox refuses is kept and sent
/// later, once, in order.
#[test]
fn topics_leave_the_reply_reserve_and_are_kept_until_sent() {
    let mut d = dev();
    let mut o = Out::default();
    // A stream without an end: it underruns (a fault) and stops (a Credit).
    enq(&mut d, &mut o, &seg(0, StreamMark::Start(10), 5, 0));
    let _ = o.acks();
    let topic_seq = |m: &Vec<u8>| match split(m).unwrap().0.seq_no {
        VarSeq::Seq1(s) => s,
        other => panic!("topic seq {other:?}"),
    };
    // The topic number before the refusals.
    d.poll(&mut o);
    let before = o.0.iter().next_back().map(topic_seq);
    o.0.clear();
    // Only the reserve is free: every topic is refused (and counted).
    let mut b = Bounded(Out::default(), REPLY_RESERVE);
    while d.hal().now != 100 {
        d.hal_mut().now += 1;
        d.poll(&mut b);
    }
    assert!(b.0.0.is_empty());
    assert!(d.counters().tx_dropped > 0);
    // A request still gets its reply from the reserve.
    let mut buf = [0u8; BUF];
    let n = encode(&mut buf, Position::REQ_ID, 1, &GetPosition { motor: 0 }).unwrap();
    d.handle(&buf[..n], &mut b);
    let p: Vec<PositionResult> = b.0.take(Position::RESP_ID);
    assert_eq!(p.len(), 1);
    // Room again: the fault and the Credit go out, once each.
    d.poll(&mut o);
    d.poll(&mut o);
    // Refused attempts took no topic number (minor 3): the topics sent
    // now are numbered on from the last one before, without a gap.
    let seqs: Vec<u8> = o.0.iter().map(topic_seq).collect();
    assert!(seqs.len() >= 2, "{seqs:?}");
    let first = before.map_or(0, |s| s.wrapping_add(1));
    for (i, s) in seqs.iter().enumerate() {
        assert_eq!(*s, first.wrapping_add(i as u8), "{seqs:?}");
    }
    let f: Vec<Fault> = o.take(FaultTopic::TOPIC_ID);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].code, FaultCode::QueueUnderrun);
    let c: Vec<Credit> = o.take(CreditTopic::TOPIC_ID);
    assert_eq!(c.len(), 1);
    d.poll(&mut o);
    assert!(o.take::<Fault>(FaultTopic::TOPIC_ID).is_empty());
}

#[test]
fn halt_on_idle_motors_sends_no_credit() {
    let mut d = dev();
    let mut o = Out::default();
    req(&mut d, &mut o, HaltEp::REQ_ID, &Halt);
    d.poll(&mut o);
    assert!(o.take::<Credit>(CreditTopic::TOPIC_ID).is_empty());
    // A halt that stops a moving motor does report it (once).
    enq(&mut d, &mut o, &seg(0, StreamMark::Start(10), 50, 0));
    advance(&mut d, &mut o, 20);
    req(&mut d, &mut o, HaltEp::REQ_ID, &Halt);
    d.poll(&mut o);
    let c: Vec<Credit> = o.take(CreditTopic::TOPIC_ID);
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].motor, 0);
}

#[test]
fn trailing_bytes_rejected() {
    let mut d = dev();
    let mut o = Out::default();
    let mut buf = [0u8; BUF];
    let n = encode(&mut buf, Position::REQ_ID, 1, &GetPosition { motor: 0 }).unwrap();
    buf[n] = 0;
    d.handle(&buf[..=n], &mut o);
    let e: Vec<WireError> = o.take(ERROR_KEY);
    assert_eq!(e, [WireError::DeserFailed]);
}

/// RAM budget report (run with `--nocapture`). Sizes are for the host
/// target; Cortex-M0 has the same i64 alignment (8) so they are close.
#[test]
fn size_report() {
    use core::mem::size_of;
    let q = size_of::<Queued>();
    let sh8 = size_of::<Shared<1, 8>>();
    let dev = size_of::<Device<Mock, 3, 8, 4>>() - size_of::<Mock>();
    std::println!(
        "fw-core sizes: queue slot {q} B, Device<3 motors,Q=8,P=4> {dev} B (excl. HAL), Shared<1,8> {sh8} B, Fault {} B",
        size_of::<Fault>()
    );
    // Thermal state (4 heaters, 4 PWM outputs, 4 channels) added about 0.6 KiB.
    // The split added the command, fault and message rings (about 1.6 KiB).
    // Step 3 added the interrupt side's transmit ring (9 x 66 B).
    assert!(dev < 6144, "Device grew past 6 KiB: {dev}");
}

// ------------------------------------------------------------ bootloader / system info

const MAGIC: BootloaderEnter = BootloaderEnter {
    magic: BOOTLOADER_MAGIC,
};

#[test]
fn bootloader_needs_the_magic() {
    let mut d = dev_with_bootloader(BootloaderKind::Katapult);
    let mut o = Out::default();
    // Wrong token.
    req(
        &mut d,
        &mut o,
        BootloaderEnterEp::REQ_ID,
        &BootloaderEnter { magic: 0 },
    );
    let v: Vec<BootloaderResult> = o.take(BootloaderEnterEp::RESP_ID);
    assert_eq!(v, [Err(BootloaderError::BadMagic)]);
    // Missing body: a decode error, not a reboot.
    req(&mut d, &mut o, BootloaderEnterEp::REQ_ID, &());
    assert!(
        o.take::<BootloaderResult>(BootloaderEnterEp::RESP_ID)
            .is_empty()
    );
    assert_eq!(o.0.len(), 1, "one wire error");
    // Nothing changed.
    assert!(!d.bootloader_pending());
    assert!(d.motor_enabled(0) && d.motor_enabled(1));
    req(&mut d, &mut o, GetClock::REQ_ID, &());
    assert_eq!(o.take::<ClockSample>(GetClock::RESP_ID).len(), 1);
}

fn dev_with_bootloader(kind: BootloaderKind) -> Dev {
    let mut d = dev();
    d.cfg_mut().bootloader = kind;
    d
}

#[test]
fn system_info_reports_config() {
    let mut d = dev();
    d.cfg_mut().reset_cause.independent_watchdog = true;
    d.cfg_mut().watchdog = true;
    d.cfg_mut().bench = true;
    let mut o = Out::default();
    req(&mut d, &mut o, SystemInfoEp::REQ_ID, &());
    let v: Vec<SystemInfo> = o.take(SystemInfoEp::RESP_ID);
    assert_eq!(
        v,
        [SystemInfo {
            bootloader: BootloaderKind::Simulated,
            reset_cause: ResetCause {
                independent_watchdog: true,
                ..ResetCause::default()
            },
            watchdog: true,
            // Reported only with the `bench` feature (the workspace turns
            // it on through kiseki-sim; `-p kiseki-fw-core` alone does not).
            bench: cfg!(feature = "bench"),
        }]
    );
    // No board timing here: the default hook answers NotMeasured (without
    // the `bench` feature the endpoint is unknown).
    req(
        &mut d,
        &mut o,
        TimingEp::REQ_ID,
        &TimingReq {
            page: 1,
            reset: true,
        },
    );
    let t: Vec<TimingResult> = o.take(TimingEp::RESP_ID);
    if cfg!(feature = "bench") {
        assert_eq!(t, [Err(TimingError::NotMeasured)]);
    } else {
        assert!(t.is_empty());
        assert_eq!(o.0.len(), 1, "one wire error");
    }
}

#[test]
fn bootloader_refused_for_kinds_without_software_entry() {
    for kind in [
        BootloaderKind::None,
        BootloaderKind::SdCard,
        BootloaderKind::Other,
    ] {
        let mut d = dev_with_bootloader(kind);
        let mut o = Out::default();
        req(&mut d, &mut o, BootloaderEnterEp::REQ_ID, &MAGIC);
        let v: Vec<BootloaderResult> = o.take(BootloaderEnterEp::RESP_ID);
        assert_eq!(v, [Err(BootloaderError::NotSupported)]);
        assert!(!d.bootloader_pending());
        // Drivers stay as they were.
        assert!(d.motor_enabled(0));
    }
}

/// The RP2040's ROM USB bootloader (`BootloaderKind::RomUsb`): accepted
/// like Katapult, refused while a stream runs, every driver released and
/// heaters off before the flag the board code resets on.
#[test]
fn rom_usb_bootloader_is_entered_like_katapult() {
    assert!(BootloaderKind::RomUsb.software_entry());
    let mut d = dev_with_bootloader(BootloaderKind::RomUsb);
    let mut o = Out::default();
    enq(
        &mut d,
        &mut o,
        &seg(0, StreamMark::Start(100), 1000, P1 as i64),
    );
    req(&mut d, &mut o, BootloaderEnterEp::REQ_ID, &MAGIC);
    let v: Vec<BootloaderResult> = o.take(BootloaderEnterEp::RESP_ID);
    assert_eq!(v, [Err(BootloaderError::MotorsMoving)]);
    d.halt();
    req(&mut d, &mut o, BootloaderEnterEp::REQ_ID, &MAGIC);
    let v: Vec<BootloaderResult> = o.take(BootloaderEnterEp::RESP_ID);
    assert_eq!(
        v,
        [Ok(BootloaderAck {
            kind: BootloaderKind::RomUsb,
            reboot_after_ms: BOOTLOADER_REBOOT_DELAY_MS,
        })]
    );
    assert!(d.bootloader_pending());
    assert!(!d.motor_enabled(0) && !d.motor_enabled(1));
}

#[test]
fn bootloader_refused_while_moving_then_accepted_after_halt() {
    let mut d = dev_with_bootloader(BootloaderKind::Katapult);
    let mut o = Out::default();
    enq(
        &mut d,
        &mut o,
        &seg(0, StreamMark::Start(100), 1000, P1 as i64),
    );
    assert!(o.acks()[0].is_ok());
    req(&mut d, &mut o, BootloaderEnterEp::REQ_ID, &MAGIC);
    let v: Vec<BootloaderResult> = o.take(BootloaderEnterEp::RESP_ID);
    assert_eq!(v, [Err(BootloaderError::MotorsMoving)]);
    assert!(!d.bootloader_pending());

    d.halt();
    req(&mut d, &mut o, BootloaderEnterEp::REQ_ID, &MAGIC);
    let v: Vec<BootloaderResult> = o.take(BootloaderEnterEp::RESP_ID);
    assert_eq!(
        v,
        [Ok(BootloaderAck {
            kind: BootloaderKind::Katapult,
            reboot_after_ms: BOOTLOADER_REBOOT_DELAY_MS,
        })]
    );
    assert!(d.bootloader_pending());
    // Every driver released.
    assert!(!d.motor_enabled(0) && !d.motor_enabled(1));
    // Nothing more is answered.
    req(&mut d, &mut o, Identify::REQ_ID, &());
    assert!(o.0.is_empty());
}

/// K-475: identify carries the board's image id whatever the sequence
/// number width the request used (the reply fits the smallest message
/// even after a 4-byte one: `kiseki_proto::identity::IDENTITY_REPLY_MAX`).
#[test]
fn identify_carries_the_image_id_at_every_sequence_width() {
    let mut d = dev();
    for seq in [
        VarSeq::Seq1(7),
        VarSeq::Seq2(0x1234),
        VarSeq::Seq4(0x1234_5678),
    ] {
        let mut o = Out::default();
        let mut buf = [0u8; 16];
        let n = Header {
            key: Identify::REQ_ID,
            seq_no: seq,
        }
        .write_to_slice(&mut buf)
        .unwrap();
        d.handle(&buf[..n], &mut o);
        assert_eq!(o.0.len(), 1, "{seq:?}");
        let (h, body) = split(&o.0[0]).unwrap();
        assert_eq!((h.key, h.seq_no), (Identify::RESP_ID, seq));
        let id = kiseki_proto::identity::decode_identity(body).unwrap();
        assert_eq!(
            id.image_id,
            kiseki_proto::ImageId::from_u32(MOCK_IMAGE_ID),
            "{seq:?}"
        );
    }
}

#[test]
fn host_active_follows_traffic() {
    let mut d = dev();
    assert!(!d.host_active());
    let mut o = Out::default();
    req(&mut d, &mut o, GetClock::REQ_ID, &());
    assert!(d.host_active());
}

#[test]
fn identity_defaults_derive_from_the_unique_id() {
    struct U;
    impl DeviceIdentity for U {
        fn unique_id(&self) -> &[u8] {
            &[0u8; 12]
        }
    }
    assert_eq!(U.device_id().as_str(), "q0eysk1s87ex");
    struct O;
    impl DeviceIdentity for O {
        fn unique_id(&self) -> &[u8] {
            &[1]
        }
        fn device_id(&self) -> DeviceId {
            DeviceId::new("toolhead").unwrap()
        }
    }
    assert_eq!(O.device_id().as_str(), "toolhead");
}

/// The housekeeping budget (ksk-2v2n): over a long run with motion, every
/// `tick` runs exactly one chore, each kind at its documented rate and
/// never further apart than `chore_spacing`.
#[test]
fn tick_runs_one_chore_per_call_at_the_documented_rates() {
    assert_eq!(chore_spacing(Chore::Thermal), 4);
    assert_eq!(chore_spacing(Chore::Credits), 4);
    for c in [
        Chore::HostWatch,
        Chore::Sensors,
        Chore::EddyProbeFlush,
        Chore::Board,
    ] {
        assert_eq!(chore_spacing(c), 8, "{c:?}");
    }
    let mut d = dev();
    let mut o = Out::default();
    let mut count = [0u32; Chore::COUNT];
    let mut last = [None::<u32>; Chore::COUNT];
    let mut gap = [0u32; Chore::COUNT];
    let n = 80_000u32;
    for i in 0..n {
        if i % 1000 == 0 {
            let at = d.hal().now + 20;
            enq(&mut d, &mut o, &seg(0, StreamMark::StartEnd(at), 500, 0));
        }
        d.hal_mut().now += 10;
        let c = d.tick(&mut o).index();
        count[c] += 1;
        if let Some(l) = last[c] {
            gap[c] = gap[c].max(i - l);
        }
        last[c] = Some(i);
        o.0.clear();
    }
    assert_eq!(count.iter().sum::<u32>(), n);
    for c in [
        Chore::Thermal,
        Chore::Credits,
        Chore::HostWatch,
        Chore::Sensors,
        Chore::EddyProbeFlush,
        Chore::Board,
    ] {
        let s = chore_spacing(c);
        assert_eq!(count[c.index()], n / s, "{c:?}");
        assert_eq!(gap[c.index()], s, "{c:?}");
    }
}

/// A Credit at the end of a stream leaves within one credits spacing (4
/// ticks) of the tick that ended it.
#[test]
fn stream_end_credit_leaves_within_the_credits_spacing() {
    for phase in 0..8u32 {
        let mut d = dev();
        let mut o = Out::default();
        for _ in 0..phase {
            d.hal_mut().now += 10;
            d.tick(&mut o);
        }
        o.0.clear();
        let t0 = d.hal().now + 20;
        enq(&mut d, &mut o, &seg(0, StreamMark::StartEnd(t0), 50, 0));
        o.acks();
        let mut ended = None;
        let mut credit = None;
        for i in 0..100u32 {
            d.hal_mut().now += 10;
            d.tick(&mut o);
            if ended.is_none() && !d.motor_busy(0) {
                ended = Some(i);
            }
            if credit.is_none() && !o.take::<Credit>(CreditTopic::TOPIC_ID).is_empty() {
                credit = Some(i);
            }
        }
        let (e, c) = (ended.unwrap(), credit.unwrap());
        assert!(
            c >= e && c - e < chore_spacing(Chore::Credits),
            "phase {phase}: {e} {c}"
        );
    }
}

/// `Ring::clear` is O(1) but leaves nothing reachable.
#[test]
fn halt_then_restream_sees_no_stale_segments() {
    let mut d = dev();
    let mut o = Out::default();
    enq(&mut d, &mut o, &seg(0, StreamMark::Start(100), 50, 0));
    enq(&mut d, &mut o, &seg(1, StreamMark::Mid, 50, 0));
    req(&mut d, &mut o, HaltEp::REQ_ID, &Halt);
    o.0.clear();
    enq(&mut d, &mut o, &seg(0, StreamMark::StartEnd(200), 50, 0));
    assert!(o.acks().iter().all(Result::is_ok));
    advance(&mut d, &mut o, 1000);
    assert!(!d.motor_busy(0));
    assert!(d.fault().is_none(), "{:?}", d.fault());
}

/// Board mode `set_link_deferred`: the motion tick only queues what
/// housekeeping hands the link; `link_work` (thread mode) sends it, and the
/// Credit rules of `docs/protocol.md` "Credit" hold unchanged: the same
/// Credits (free, completed) as the immediate mode, each exactly once, even
/// when a discarding entry point (`host_link_lost`) runs in between.
#[test]
fn deferred_link_sends_the_same_credits_once() {
    // mode 0: immediate; 1: link_work every 7th tick; 2: link_work_step
    // (one message per call, as the firmware loops it) every 7th tick.
    let run = |mode: u8| {
        let deferred = mode > 0;
        let mut d = dev();
        d.set_link_deferred(deferred);
        let mut o = Out::default();
        for s in 0..4u8 {
            let mark = match s {
                0 => StreamMark::Start(10),
                3 => StreamMark::End,
                _ => StreamMark::Mid,
            };
            enq(&mut d, &mut o, &seg(s, mark, 5, 0));
        }
        let _ = o.acks();
        let mut tick_out = Out::default();
        let mut credits = Vec::new();
        let mut quiet_ran = !deferred;
        while d.hal().now != 400 {
            d.hal_mut().now += 1;
            d.tick(&mut tick_out);
            if deferred {
                assert!(
                    tick_out.take::<Credit>(CreditTopic::TOPIC_ID).is_empty(),
                    "a Credit serialised inside the tick"
                );
                // Thread mode is slow: it runs every 7th tick only, and a
                // discarding entry point runs while something is queued.
                if !quiet_ran && d.link_pending() {
                    quiet_ran = true;
                    d.raise_fault(Fault {
                        source: FaultSource::System,
                        code: FaultCode::HeaterDeadline,
                        severity: Severity::Warning,
                        tick: 0,
                        detail: 0,
                    });
                    assert!(d.link_pending(), "kept for link_work");
                }
                if d.hal().now.is_multiple_of(7) && d.link_pending() {
                    if mode == 2 {
                        let mut n = 0;
                        while d.link_work_step(&mut o) {
                            n += 1;
                            assert!(n < 64, "link_work_step never drains");
                        }
                    } else {
                        d.link_work(&mut o);
                    }
                }
            }
            credits.extend(tick_out.take::<Credit>(CreditTopic::TOPIC_ID));
            credits.extend(o.take::<Credit>(CreditTopic::TOPIC_ID));
        }
        d.link_work(&mut o);
        credits.extend(o.take::<Credit>(CreditTopic::TOPIC_ID));
        assert!(!d.link_pending());
        assert!(quiet_ran);
        assert!(d.fault().is_none());
        credits
    };
    let now = run(0);
    let later = run(1);
    assert!(!now.is_empty());
    assert_eq!(now, later);
    assert_eq!(now, run(2));
}

/// Thread mode starved: `link_work` does not run for the whole stream.
/// Nothing is serialised in the tick, the stream still completes (the
/// device does not depend on Credits leaving), the last Credit per motor
/// reports the final free count once thread mode runs, and every Credit
/// that could not be queued is counted (`tx_dropped`) or owed again.
#[test]
fn starved_link_work_loses_no_final_credit() {
    let final_credits = |starve: bool| {
        let mut d = dev();
        d.set_link_deferred(starve);
        let mut o = Out::default();
        for s in 0..4u8 {
            let mark = match s {
                0 => StreamMark::Start(10),
                3 => StreamMark::End,
                _ => StreamMark::Mid,
            };
            enq(&mut d, &mut o, &seg(s, mark, 5, 0));
        }
        let _ = o.acks();
        let mut tick_out = Out::default();
        let mut credits = Vec::new();
        while d.hal().now != 2000 {
            d.hal_mut().now += 1;
            d.tick(&mut tick_out);
            credits.extend(tick_out.take::<Credit>(CreditTopic::TOPIC_ID));
        }
        if starve {
            assert!(credits.is_empty(), "a Credit left without link_work");
        }
        d.link_work(&mut o);
        credits.extend(o.take::<Credit>(CreditTopic::TOPIC_ID));
        assert!(!d.link_pending());
        assert!(d.fault().is_none());
        let mut last = std::collections::BTreeMap::new();
        for c in credits {
            last.insert(c.motor, c.free);
        }
        last
    };
    let now = final_credits(false);
    assert!(!now.is_empty());
    assert_eq!(now, final_credits(true));
}

/// Four motors whose segments all end and start in the same ticks (bench
/// profile c's shape, ksk-afus): every segment after a stream's first is
/// staged out of its ring ahead of the boundary (one motor per tick), so a
/// boundary tick pops no ring; positions are exact.
#[test]
fn four_motors_switch_segments_in_the_same_tick() {
    let mut d: Device<Mock, 4, 4, 0> = Device::new(
        Mock::default(),
        Config {
            board_hash: 0,
            link: LinkKind::Virtual,
            tick_rate_hz: 1_000_000,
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
    let mut o = Out::default();
    for motor in 0..4 {
        d.motor_enable(MotorEnable {
            motor,
            enable: true,
        })
        .unwrap();
    }
    let one = kiseki_motion_eval::ONE;
    let push = |d: &mut Device<Mock, 4, 4, 0>, o: &mut Out, motor: u8, s: u8, mark: StreamMark| {
        // The last segment at rest (a stream ends at rest).
        let v = if matches!(mark, StreamMark::End) {
            0
        } else {
            one / 2 + i64::from(motor) * one / 8
        };
        let mut x = seg(s, mark, 20, v);
        x.motor = motor;
        let mut buf = [0u8; BUF];
        let (key, n) = match x.mark {
            StreamMark::Start(t) => (
                StartStream::REQ_ID,
                encode(
                    &mut buf,
                    StartStream::REQ_ID,
                    1,
                    &StreamStart {
                        motor,
                        seq: s,
                        start: t,
                        end: false,
                        segment: x.segment,
                    },
                )
                .unwrap(),
            ),
            StreamMark::End => (
                EnqueueEnd::REQ_ID,
                encode(
                    &mut buf,
                    EnqueueEnd::REQ_ID,
                    1,
                    &EnqueueSegment {
                        motor,
                        seq: s,
                        segment: x.segment,
                    },
                )
                .unwrap(),
            ),
            _ => (
                Enqueue::REQ_ID,
                encode(
                    &mut buf,
                    Enqueue::REQ_ID,
                    1,
                    &EnqueueSegment {
                        motor,
                        seq: s,
                        segment: x.segment,
                    },
                )
                .unwrap(),
            ),
        };
        let _ = key;
        d.handle(&buf[..n], o);
    };
    // Segments 0..3 now (ring depth 4), the rest as room comes free.
    for motor in 0..4 {
        push(&mut d, &mut o, motor, 0, StreamMark::Start(100));
        for s in 1..4 {
            push(&mut d, &mut o, motor, s, StreamMark::Mid);
        }
    }
    let mut next = [4u8; 4];
    let total = 12u8;
    while d.hal().now != 100 + 10 * 20 * u32::from(total) + 50 {
        d.hal_mut().now = d.hal().now.wrapping_add(1);
        d.tick(&mut o);
        // One more segment per motor in the middle of each segment.
        let now = d.hal().now;
        if now < 200 || (now - 100) % 200 != 100 {
            continue;
        }
        for motor in 0..4u8 {
            let i = usize::from(motor);
            if next[i] < total {
                let mark = if next[i] + 1 == total {
                    StreamMark::End
                } else {
                    StreamMark::Mid
                };
                push(&mut d, &mut o, motor, next[i], mark);
                next[i] += 1;
            }
        }
    }
    let acks: Vec<EnqueueResult> = o.acks();
    assert!(acks.iter().all(Result::is_ok), "{acks:?}");
    assert!(d.fault().is_none(), "{:?}", d.fault());
    assert_eq!(d.segment_starts(), 4 * u32::from(total));
    // No segment start popped the ring in its own tick: the four stream
    // starts were staged in the ticks before (review C, major 3).
    assert_eq!(d.segment_start_pops(), 0);
    for motor in 0..4usize {
        let v = 0.5 + motor as f64 / 8.0;
        let want = (v * 20.0 * f64::from(total - 1)).floor() as i64;
        assert_eq!(d.hal().steps[motor], want, "motor {motor}");
    }
}

/// A tick entered ten periods late evaluates at most `CATCH_UP` samples per
/// motor; the rest follow in the next ticks, and the position ends exact.
#[test]
fn late_tick_catch_up_is_bounded() {
    let mut d = dev();
    let mut o = Out::default();
    let one = kiseki_motion_eval::ONE;
    enq(&mut d, &mut o, &seg(0, StreamMark::Start(100), 50, one));
    enq(&mut d, &mut o, &seg(1, StreamMark::End, 1, 0));
    advance(&mut d, &mut o, 150);
    let before = d.hal().steps[0];
    assert_eq!(d.catch_up_capped(), 0, "on time: no capped catch-up");
    d.hal_mut().now = 250;
    d.tick(&mut o);
    let bound = i64::from(crate::motion::CATCH_UP);
    assert_eq!(d.hal().steps[0] - before, bound);
    // The lag left behind is counted (the timing statistics report it).
    assert_eq!(d.catch_up_capped(), 1);
    advance(&mut d, &mut o, 1000);
    assert!(d.catch_up_capped() > 1, "still behind in the next ticks");
    assert_eq!(d.hal().steps[0], 50);
    assert!(d.fault().is_none(), "{:?}", d.fault());
}
