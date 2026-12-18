// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Eddy-current probe: configuration job, samples, stream, eddy probe trigger.
extern crate std;
use super::*;
use kiseki_motion_eval::ONE;
use std::vec::Vec;

const BUF: usize = 255;
const MT: u32 = 10;

#[derive(Default, Debug)]
struct Mock {
    now: Tick,
    steps: [i64; 2],
    eddy_probes: u8,
}

impl Clock for Mock {
    fn now(&self) -> Tick {
        self.now
    }
}
impl Pins for Mock {
    fn pin_count(&self) -> u8 {
        0
    }
    fn toggle(&mut self, _pin: u8) {}
}
impl StepOutput for Mock {
    fn step(&mut self, motor: u8, steps: i32) {
        self.steps[usize::from(motor)] += i64::from(steps);
    }
}
impl DeviceIdentity for Mock {}
impl EddyProbes for Mock {
    const EDDY_PROBE: bool = true;
    fn eddy_probe_count(&self) -> u8 {
        self.eddy_probes
    }
}
impl Thermal for Mock {}
impl crate::Leds for Mock {}
impl crate::Accelerometers for Mock {}
impl crate::LoadCells for Mock {}
impl Sensors for Mock {
    fn sensor_count(&self) -> u8 {
        0
    }
    fn read(&mut self, _s: u8) -> u16 {
        0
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

type Dev = Device<Mock, 2, 4, 0>;

/// 10 kHz ticks (1 ms = 10 ticks).
fn dev(eddy_probes: u8) -> Dev {
    let mut d = Device::new(
        Mock {
            eddy_probes,
            ..Mock::default()
        },
        Config {
            board_hash: 0,
            link: LinkKind::Virtual,
            tick_rate_hz: 10_000,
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
    d.hal_mut().now = 1000;
    for motor in 0..2 {
        d.motor_enable(MotorEnable {
            motor,
            enable: true,
        })
        .unwrap();
    }
    d
}

fn send<T: Serialize>(d: &mut Dev, out: &mut Out, key: WireKey, body: &T) {
    let mut buf = [0u8; BUF];
    let n = encode(&mut buf, key, 1, body).unwrap();
    d.handle(&buf[..n], out);
}

fn reply<T: for<'a> serde::Deserialize<'a>>(d: &mut Dev, key: WireKey, body: &impl Serialize) -> T {
    let mut o = Out::default();
    send(d, &mut o, key, body);
    let mut v: Vec<T> = o.take(key);
    assert_eq!(v.len(), 1);
    v.remove(0)
}

fn cfg() -> EddyProbeConfig {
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
        clock: EddyProbeClock::External,
        deglitch: 5,
        sample_offset_ticks: 25,
        stale_ticks: 140,
        far_status: kiseki_proto::EDDY_PROBE_STATUS_AHE,
    }
}

/// Configure eddy probe 0 and finish the job successfully.
fn configure(d: &mut Dev) {
    let mut o = Out::default();
    send(d, &mut o, EddyProbeConfigEp::REQ_ID, &cfg());
    assert!(o.0.is_empty(), "accepted jobs answer later");
    let job = d.take_eddy_probe_job().unwrap();
    assert_eq!(job.cfg, cfg());
    assert!(d.take_eddy_probe_job().is_none());
    let id = EddyProbeChipId {
        manufacturer: 0x5449,
        device: 0x3055,
    };
    d.finish_eddy_probe_job(Ok(id), &mut o);
    let r: Vec<EddyProbeConfigResult> = o.take(EddyProbeConfigEp::RESP_ID);
    assert_eq!(r, std::vec![Ok(id)]);
}

fn sample(d: &mut Dev, v: u32) {
    let now = d.hal().now;
    d.eddy_probe_sample(0, now, EddyProbeReading::Data(v));
}

const G: GroupRef = GroupRef { group: 1, seq: 3 };

fn arm(d: &mut Dev, threshold: u32, count: u8) -> ArmResult {
    let a = TriggerArm {
        group: G,
        condition: TriggerCondition::EddyProbe {
            eddy_probe: 0,
            above: true,
            threshold,
            count,
        },
        alive_ticks: 0,
    };
    reply(d, TriggerArmEp::REQ_ID, &a)
}

fn join_and_move(d: &mut Dev) {
    let j = GroupJoin {
        group: G,
        motors: 1,
        keepalive_ticks: 0,
    };
    let r: JoinResult = reply(d, GroupJoinEp::REQ_ID, &j);
    r.unwrap();
}

fn stream(d: &mut Dev) {
    let w = kiseki_motion_eval::Segment::from_internal(1000, ONE, 0, 0);
    let now = d.hal().now;
    let s = StreamStart {
        motor: 0,
        seq: 0,
        start: now + 5,
        end: false,
        segment: WireSegment {
            duration: 1000,
            d1: w.d1,
            d2: 0,
            d3: 0,
        },
    };
    let r: EnqueueResult = reply(d, StartStream::REQ_ID, &s);
    r.unwrap();
}

fn tick(d: &mut Dev, out: &mut Out, n: u32) {
    for _ in 0..n {
        d.hal_mut().now = d.hal().now.wrapping_add(1);
        d.poll(out);
    }
}

#[test]
fn no_eddy_probe_and_bad_parameters_are_refused() {
    let mut d = dev(0);
    let r: EddyProbeConfigResult = reply(&mut d, EddyProbeConfigEp::REQ_ID, &cfg());
    assert_eq!(r, Err(EddyProbeError::NoSuchEddyProbe));
    let mut d = dev(1);
    for bad in [
        EddyProbeConfig { rcount: 8, ..cfg() },
        EddyProbeConfig {
            settlecount: 3,
            ..cfg()
        },
        EddyProbeConfig {
            clock_dividers: 0x0001,
            ..cfg()
        },
        EddyProbeConfig {
            clock_dividers: 0x2000,
            ..cfg()
        },
        EddyProbeConfig {
            clock_dividers: 0x2401,
            ..cfg()
        },
        EddyProbeConfig {
            idrive: 32,
            ..cfg()
        },
        EddyProbeConfig {
            deglitch: 3,
            ..cfg()
        },
        EddyProbeConfig {
            channel: 2,
            ..cfg()
        },
        EddyProbeConfig {
            address: 0x80,
            ..cfg()
        },
        EddyProbeConfig {
            stale_ticks: 9,
            ..cfg()
        },
    ] {
        let r: EddyProbeConfigResult = reply(&mut d, EddyProbeConfigEp::REQ_ID, &bad);
        assert_eq!(r, Err(EddyProbeError::BadParameter), "{bad:?}");
    }
    // One job at a time.
    let mut o = Out::default();
    send(&mut d, &mut o, EddyProbeConfigEp::REQ_ID, &cfg());
    let r: EddyProbeConfigResult = reply(&mut d, EddyProbeConfigEp::REQ_ID, &cfg());
    assert_eq!(r, Err(EddyProbeError::Busy));
}

#[test]
fn samples_before_configuration_are_ignored_and_a_failed_job_leaves_it_unconfigured() {
    let mut d = dev(1);
    sample(&mut d, 1000);
    assert_eq!(arm(&mut d, 2000, 1), Err(GroupError::EddyProbeNotReady));
    let mut o = Out::default();
    send(&mut d, &mut o, EddyProbeConfigEp::REQ_ID, &cfg());
    let _ = d.take_eddy_probe_job().unwrap();
    d.finish_eddy_probe_job(Err(EddyProbeError::NoChip), &mut o);
    let r: Vec<EddyProbeConfigResult> = o.take(EddyProbeConfigEp::RESP_ID);
    assert_eq!(r, std::vec![Err(EddyProbeError::NoChip)]);
    assert!(d.eddy_probe_config(0).is_none());
    sample(&mut d, 1000);
    assert_eq!(arm(&mut d, 2000, 1), Err(GroupError::EddyProbeNotReady));
}

#[test]
fn arming_needs_a_fresh_good_sample_below_the_threshold() {
    let mut d = dev(1);
    configure(&mut d);
    assert_eq!(arm(&mut d, 2000, 1), Err(GroupError::EddyProbeNotReady));
    // Error flag (ERR_AE).
    let now = d.hal().now;
    d.eddy_probe_sample(0, now, EddyProbeReading::Data(0x1000_0400));
    assert_eq!(arm(&mut d, 2000, 1), Err(GroupError::EddyProbeNotReady));
    // Bus error.
    d.eddy_probe_sample(0, now, EddyProbeReading::Bus);
    assert_eq!(arm(&mut d, 2000, 1), Err(GroupError::EddyProbeNotReady));
    // Already past: refused, like a switch that reads triggered.
    sample(&mut d, 2500);
    assert_eq!(arm(&mut d, 2000, 1), Err(GroupError::AlreadyTriggered));
    // Stale: older than stale_ticks (sample tick = read - 25 offset).
    sample(&mut d, 1500);
    let mut o = Out::default();
    tick(&mut d, &mut o, 120);
    assert_eq!(arm(&mut d, 2000, 1), Err(GroupError::EddyProbeNotReady));
    sample(&mut d, 1500);
    assert_eq!(arm(&mut d, 0x1000_0000, 1), Err(GroupError::BadParameter));
    assert_eq!(arm(&mut d, 2000, 0), Err(GroupError::BadParameter));
    assert_eq!(
        arm(&mut d, 2000, EDDY_PROBE_MAX_COUNT + 1),
        Err(GroupError::BadParameter)
    );
    assert!(arm(&mut d, 2000, 1).is_ok());
    // Reconfiguring under an armed trigger is refused.
    let r: EddyProbeConfigResult = reply(&mut d, EddyProbeConfigEp::REQ_ID, &cfg());
    assert_eq!(r, Err(EddyProbeError::Armed));
}

#[test]
fn threshold_fires_after_count_samples_and_stops_on_the_same_poll() {
    let mut d = dev(1);
    configure(&mut d);
    sample(&mut d, 1000);
    join_and_move(&mut d);
    arm(&mut d, 2000, 2).unwrap();
    stream(&mut d);
    let mut o = Out::default();
    tick(&mut d, &mut o, 30);
    sample(&mut d, 1900);
    tick(&mut d, &mut o, 30);
    // First past sample: the run starts here.
    let first = d.hal().now - 25;
    sample(&mut d, 2100);
    tick(&mut d, &mut o, 30);
    assert!(o.take::<Triggered>(TriggeredTopic::TOPIC_ID).is_empty());
    let moved = d.hal().steps[0];
    assert!(moved > 0);
    sample(&mut d, 2200);
    tick(&mut d, &mut o, 1);
    let t: Vec<Triggered> = o.take(TriggeredTopic::TOPIC_ID);
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].tick, first, "trigger tick = first sample of the run");
    let s: Vec<GroupStopped> = o.take(GroupStoppedTopic::TOPIC_ID);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].cause, StopCause::LocalTrigger);
    let at = d.hal().steps[0];
    tick(&mut d, &mut o, 50);
    assert_eq!(d.hal().steps[0], at, "no step after the trigger");
    assert!(d.fault().is_none());
}

#[test]
fn a_sample_below_resets_the_run() {
    let mut d = dev(1);
    configure(&mut d);
    sample(&mut d, 1000);
    arm(&mut d, 2000, 2).unwrap();
    let mut o = Out::default();
    for v in [2100, 1999, 2100, 1999, 2100] {
        sample(&mut d, v);
        tick(&mut d, &mut o, 10);
    }
    assert!(o.take::<Triggered>(TriggeredTopic::TOPIC_ID).is_empty());
    sample(&mut d, 2100);
    tick(&mut d, &mut o, 1);
    assert_eq!(o.take::<Triggered>(TriggeredTopic::TOPIC_ID).len(), 1);
}

fn armed_moving() -> (Dev, Out) {
    let mut d = dev(1);
    configure(&mut d);
    sample(&mut d, 1000);
    join_and_move(&mut d);
    arm(&mut d, 2000, 1).unwrap();
    stream(&mut d);
    let mut o = Out::default();
    tick(&mut d, &mut o, 30);
    assert!(d.hal().steps[0] > 0);
    (d, o)
}

fn assert_eddy_probe_fault(d: &mut Dev, o: &mut Out, code: FaultCode) {
    let f: Vec<Fault> = o.take(FaultTopic::TOPIC_ID);
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(f[0].code, code);
    assert_eq!(f[0].source, FaultSource::EddyProbe(0));
    assert_eq!(f[0].severity, Severity::StopMotion);
    assert!(o.take::<Triggered>(TriggeredTopic::TOPIC_ID).is_empty());
    let s: Vec<GroupStopped> = o.take(GroupStoppedTopic::TOPIC_ID);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].cause, StopCause::EddyProbeFault);
    let at = d.hal().steps[0];
    tick(d, o, 50);
    assert_eq!(d.hal().steps[0], at, "stopped");
    assert!(d.fault().is_some());
}

#[test]
fn an_error_reading_while_armed_stops_and_faults() {
    for reading in [
        EddyProbeReading::Data(0x8000_0100),
        EddyProbeReading::Data(0x2000_0100),
        EddyProbeReading::Status(0x0200),
        EddyProbeReading::Bus,
    ] {
        let (mut d, mut o) = armed_moving();
        let now = d.hal().now;
        d.eddy_probe_sample(0, now, reading);
        tick(&mut d, &mut o, 1);
        assert_eddy_probe_fault(&mut d, &mut o, FaultCode::EddyProbeError);
    }
}

#[test]
fn no_fresh_sample_while_armed_stops_and_faults() {
    let (mut d, mut o) = armed_moving();
    // The last sample is 30 + 25 ticks old; stale at 140.
    tick(&mut d, &mut o, 80);
    assert!(d.fault().is_none());
    tick(&mut d, &mut o, 10);
    assert_eddy_probe_fault(&mut d, &mut o, FaultCode::EddyProbeStale);
}

/// Homing from far with amplitude-high present (`docs/eddy-probe.md`,
/// "Chip error flags"): a tolerated "far" reading arms, keeps the trigger
/// fresh, never counts toward it (it resets a run), and the approach then
/// triggers on real data near the bed.
#[test]
fn far_readings_arm_stay_fresh_and_never_trigger() {
    let mut d = dev(1);
    configure(&mut d);
    let far = |d: &mut Dev| {
        let now = d.hal().now;
        d.eddy_probe_sample(
            0,
            now,
            EddyProbeReading::Far(kiseki_proto::EDDY_PROBE_STATUS_AHE),
        );
    };
    far(&mut d);
    join_and_move(&mut d);
    // Far only: arms (not already triggered, not "not ready").
    arm(&mut d, 2000, 2).unwrap();
    stream(&mut d);
    let mut o = Out::default();
    // Far for longer than stale_ticks (140): fresh, no fault, no trigger.
    for _ in 0..10 {
        far(&mut d);
        tick(&mut d, &mut o, 30);
    }
    assert!(d.fault().is_none());
    assert!(o.take::<Triggered>(TriggeredTopic::TOPIC_ID).is_empty());
    // A far reading between two past samples resets the run.
    sample(&mut d, 2100);
    tick(&mut d, &mut o, 10);
    far(&mut d);
    tick(&mut d, &mut o, 10);
    sample(&mut d, 2100);
    tick(&mut d, &mut o, 10);
    assert!(o.take::<Triggered>(TriggeredTopic::TOPIC_ID).is_empty());
    assert!(d.hal().steps[0] > 0, "still moving");
    sample(&mut d, 2200);
    tick(&mut d, &mut o, 1);
    assert_eq!(o.take::<Triggered>(TriggeredTopic::TOPIC_ID).len(), 1);
    assert!(d.fault().is_none());
}

/// Far readings stop coming: stale, as for any other sample.
#[test]
fn far_readings_that_stop_go_stale() {
    let mut d = dev(1);
    configure(&mut d);
    let now = d.hal().now;
    d.eddy_probe_sample(
        0,
        now,
        EddyProbeReading::Far(kiseki_proto::EDDY_PROBE_STATUS_AHE),
    );
    join_and_move(&mut d);
    arm(&mut d, 2000, 1).unwrap();
    stream(&mut d);
    let mut o = Out::default();
    tick(&mut d, &mut o, 120);
    assert_eddy_probe_fault(&mut d, &mut o, FaultCode::EddyProbeStale);
}

/// A far mask naming anything but amplitude-high is refused.
#[test]
fn far_mask_beyond_amplitude_high_is_refused() {
    let mut d = dev(1);
    for bad in [0x0200u16, 0x2000, 0x0100, 0x0800, 0x1000, 0x0001] {
        let c = EddyProbeConfig {
            far_status: kiseki_proto::EDDY_PROBE_STATUS_AHE | bad,
            ..cfg()
        };
        let r: EddyProbeConfigResult = reply(&mut d, EddyProbeConfigEp::REQ_ID, &c);
        assert_eq!(r, Err(EddyProbeError::BadParameter), "{bad:#x}");
    }
}

#[test]
fn stream_batches_are_decimated_and_rate_bounded() {
    let mut d = dev(1);
    configure(&mut d);
    let r: EddyProbeStreamResult = reply(
        &mut d,
        EddyProbeStreamEp::REQ_ID,
        &EddyProbeStream {
            eddy_probe: 0,
            decimate: 2,
        },
    );
    r.unwrap();
    let mut o = Out::default();
    // 64 samples, one per tick: 32 kept, 4 per batch; batches at most one
    // per 15 ms = 150 ticks, so most are dropped.
    for i in 0..64 {
        sample(&mut d, 1000 + i);
        tick(&mut d, &mut o, 1);
    }
    let b: Vec<EddyProbeBatch> = o.take(EddyProbeTopic::TOPIC_ID);
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].count, 4);
    let v: Vec<u32> = b[0]
        .samples
        .iter()
        .map(|s| s.reading.value().unwrap())
        .collect();
    assert_eq!(v, std::vec![1001, 1003, 1005, 1007]);
    tick(&mut d, &mut o, 200);
    let b: Vec<EddyProbeBatch> = o.take(EddyProbeTopic::TOPIC_ID);
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].dropped, 24, "32 kept - 4 sent - 4 buffered");
    // Off.
    let r: EddyProbeStreamResult = reply(
        &mut d,
        EddyProbeStreamEp::REQ_ID,
        &EddyProbeStream {
            eddy_probe: 0,
            decimate: 0,
        },
    );
    r.unwrap();
    for i in 0..10 {
        sample(&mut d, i);
        tick(&mut d, &mut o, 300);
    }
    assert!(
        o.take::<EddyProbeBatch>(EddyProbeTopic::TOPIC_ID)
            .is_empty()
    );
}

/// Row "eddy probe trigger" (`docs/proposals/firmware-contexts-proposal.md` section 4):
/// M reads the eddy probe cell while L is mid-write (a collision): it sees no
/// new sample that tick and fires on the next, with the same trigger tick;
/// the stop is late by one motion tick, no fault.
#[test]
fn ctx_eddy_probe_cell_collision_fires_one_tick_later_with_the_same_trigger_tick() {
    let mut d = dev(1);
    configure(&mut d);
    sample(&mut d, 1000);
    join_and_move(&mut d);
    arm(&mut d, 2000, 2).unwrap();
    stream(&mut d);
    let mut o = Out::default();
    tick(&mut d, &mut o, 30);
    sample(&mut d, 1900);
    tick(&mut d, &mut o, 30);
    // As `threshold_fires_after_count_samples_and_stops_on_the_same_poll`.
    let first = d.hal().now - 25;
    sample(&mut d, 2100);
    tick(&mut d, &mut o, 30);
    sample(&mut d, 2200);
    d.sh.eddy_probe_cell_for_test(0).hold_for_test(true);
    tick(&mut d, &mut o, 1);
    assert!(o.take::<Triggered>(TriggeredTopic::TOPIC_ID).is_empty());
    d.sh.eddy_probe_cell_for_test(0).hold_for_test(false);
    tick(&mut d, &mut o, 1);
    let t: Vec<Triggered> = o.take(TriggeredTopic::TOPIC_ID);
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].tick, first, "trigger tick = first sample of the run");
    assert!(d.fault().is_none());
}

#[test]
fn poll_timing_is_reported_per_window() {
    let mut d = dev(0);
    let r: EddyProbeStatsResult = reply(&mut d, EddyProbeStatsEp::REQ_ID, &0u8);
    assert_eq!(r, Err(EddyProbeError::NoSuchEddyProbe));
    let mut d = dev(1);
    let r: EddyProbeStatsResult = reply(&mut d, EddyProbeStatsEp::REQ_ID, &0u8);
    assert_eq!(r, Ok(EddyProbeStats::default()));
    d.eddy_probe_poll_time(0, 1_500, 2_000);
    d.eddy_probe_poll_time(0, 2_400, 2_900);
    d.eddy_probe_poll_time(0, 1_400, 0);
    d.eddy_probe_poll_time(7, 9_999, 9_999); // no such eddy probe: ignored
    let r: EddyProbeStatsResult = reply(&mut d, EddyProbeStatsEp::REQ_ID, &0u8);
    let s = r.unwrap();
    assert_eq!(s.polls, 3);
    assert_eq!((s.poll_min_us, s.poll_max_us), (1_400, 2_400));
    assert_eq!(s.interval_max_us, 2_900);
    // Running mean from 1500: + (2400-1500)/16, then towards 1400.
    assert!((1_500..1_560).contains(&s.poll_typical_us), "{s:?}");
    // A new window; the typical value stays; saturation to u16.
    let r: EddyProbeStatsResult = reply(&mut d, EddyProbeStatsEp::REQ_ID, &0u8);
    let t = r.unwrap();
    assert_eq!(
        (t.polls, t.poll_min_us, t.poll_max_us, t.interval_max_us),
        (0, 0, 0, 0)
    );
    assert_eq!(t.poll_typical_us, s.poll_typical_us);
    d.eddy_probe_poll_time(0, u32::MAX, u32::MAX);
    let r: EddyProbeStatsResult = reply(&mut d, EddyProbeStatsEp::REQ_ID, &0u8);
    let u = r.unwrap();
    assert_eq!((u.poll_max_us, u.interval_max_us), (u16::MAX, u16::MAX));
}

/// K-793: an eddy trigger seen in a motion tick that hit its catch-up cap
/// is stamped at its sample's tick minus the step lag of that tick (the lag
/// at the sample's own tick is not known: the lag now stands in for it),
/// and the lag is reported in the disarm.
#[test]
fn eddy_trigger_after_a_capped_catch_up_is_shifted_by_the_lag() {
    let mut d = dev(1);
    configure(&mut d);
    sample(&mut d, 1000);
    join_and_move(&mut d);
    arm(&mut d, 2000, 1).unwrap();
    let start = d.hal().now + 5;
    stream(&mut d);
    let mut o = Out::default();
    tick(&mut d, &mut o, 30);
    // A past sample, then a motion tick entered 100 ticks late.
    sample(&mut d, 2100);
    let s_tick = d.hal().now - 25;
    d.hal_mut().now += 100;
    d.poll(&mut o);
    assert!(d.catch_up_capped() > 0);
    let now = d.hal().now;
    let p = d.position(0).unwrap();
    assert!(!p.moving);
    let last = start + (p.stream_ticks - 1) * MT;
    let lag = now - last;
    assert!(lag > 2 * MT, "{lag}");
    let t: Vec<Triggered> = o.take(TriggeredTopic::TOPIC_ID);
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].tick, s_tick - lag);
    let a: DisarmAck = reply(&mut d, GroupDisarmEp::REQ_ID, &G);
    assert_eq!(a.max_lag, lag);
    assert_eq!(a.triggered, Some(s_tick - lag));
}
