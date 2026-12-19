// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Load cell: configuration, samples, filter, stream, load-cell trigger
//! (`TriggerCondition::LoadCell`).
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
    load_cells: u8,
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
impl EddyProbes for Mock {}
impl Thermal for Mock {}
impl crate::Leds for Mock {}
impl crate::Accelerometers for Mock {}
impl crate::LoadCells for Mock {
    const LOAD_CELL: bool = true;
    fn load_cell_count(&self) -> u8 {
        self.load_cells
    }
}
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
fn dev(load_cells: u8) -> Dev {
    let mut d = Device::new(
        Mock {
            load_cells,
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

fn cfg() -> LoadCellConfig {
    LoadCellConfig {
        load_cell: 0,
        gain: LoadCellGain::A128,
        sample_offset_ticks: 25,
        ready_timeout_us: 40_000,
        stale_ticks: 140,
    }
}

fn configure(d: &mut Dev) -> u32 {
    let r: LoadCellConfigResult = reply(d, LoadCellConfigEp::REQ_ID, &cfg());
    r.unwrap();
    let (c, generation) = d.load_cell_config(0).unwrap();
    assert_eq!(c, cfg());
    generation
}

/// Push three readings whose median is `v` (not all equal: a run of equal
/// readings is a stuck chip).
fn settle(d: &mut Dev, v: i32) {
    for x in [v - 1, v + 1, v] {
        sample(d, x);
    }
}

fn sample(d: &mut Dev, v: i32) {
    let now = d.hal().now;
    let g = d.load_cell_config(0).unwrap().1;
    d.load_cell_sample(0, g, now, LoadCellReading::Raw(v));
}

fn failed(d: &mut Dev, f: LoadCellFailure) {
    let now = d.hal().now;
    let g = d.load_cell_config(0).unwrap().1;
    d.load_cell_sample(0, g, now, LoadCellReading::Failed(f));
}

const G: GroupRef = GroupRef { group: 1, seq: 3 };
const TARE: i32 = -200_000;

fn arm_with(
    d: &mut Dev,
    direction: LoadCellDirection,
    threshold: u32,
    limit: u32,
    count: u8,
) -> ArmResult {
    let a = TriggerArm {
        group: G,
        condition: TriggerCondition::LoadCell {
            load_cell: 0,
            tare: TARE,
            direction,
            threshold,
            limit,
            count,
        },
        alive_ticks: 0,
    };
    reply(d, TriggerArmEp::REQ_ID, &a)
}

fn arm(d: &mut Dev, count: u8) -> ArmResult {
    arm_with(d, LoadCellDirection::Positive, 30_000, 150_000, count)
}

fn join(d: &mut Dev) {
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
fn no_load_cell_and_bad_parameters_are_refused() {
    let mut d = dev(0);
    let r: LoadCellConfigResult = reply(&mut d, LoadCellConfigEp::REQ_ID, &cfg());
    assert_eq!(r, Err(LoadCellError::NoSuchLoadCell));
    assert_eq!(arm(&mut d, 1), Err(GroupError::NoSuchInput));
    let mut d = dev(1);
    for bad in [
        LoadCellConfig {
            stale_ticks: 9,
            ..cfg()
        },
        LoadCellConfig {
            stale_ticks: 1 << 31,
            ..cfg()
        },
        LoadCellConfig {
            ready_timeout_us: 999,
            ..cfg()
        },
    ] {
        let r: LoadCellConfigResult = reply(&mut d, LoadCellConfigEp::REQ_ID, &bad);
        assert_eq!(r, Err(LoadCellError::BadParameter), "{bad:?}");
    }
    assert!(d.load_cell_config(0).is_none());
    configure(&mut d);
    settle(&mut d, TARE);
    let p = LoadCellDirection::Positive;
    for (t, l, c) in [
        (0, 100, 1),
        (1 << 24, (1 << 24) + 1, 1),
        (100, 100, 1),
        (100, 1 << 25, 1),
        (100, 200, 0),
        (100, 200, LOAD_CELL_MAX_COUNT + 1),
    ] {
        assert_eq!(
            arm_with(&mut d, p, t, l, c),
            Err(GroupError::BadParameter),
            "{t} {l} {c}"
        );
    }
    assert!(arm_with(&mut d, p, 100, 200, LOAD_CELL_MAX_COUNT).is_ok());
}

#[test]
fn arming_needs_a_fresh_good_filtered_sample_inside_the_limits() {
    let mut d = dev(1);
    configure(&mut d);
    assert_eq!(arm(&mut d, 1), Err(GroupError::LoadCellNotReady));
    failed(&mut d, LoadCellFailure::NoDataReady);
    assert_eq!(arm(&mut d, 1), Err(GroupError::LoadCellNotReady));
    // Already pressed: refused like a switch that reads triggered.
    settle(&mut d, TARE + 40_000);
    assert_eq!(arm(&mut d, 1), Err(GroupError::AlreadyTriggered));
    // Past the force limit the other way: not ready (a wrong tare or sign).
    settle(&mut d, TARE - 200_000);
    assert_eq!(arm(&mut d, 1), Err(GroupError::LoadCellNotReady));
    settle(&mut d, TARE);
    let mut o = Out::default();
    tick(&mut d, &mut o, 120);
    assert_eq!(arm(&mut d, 1), Err(GroupError::LoadCellNotReady), "stale");
    settle(&mut d, TARE);
    assert!(arm(&mut d, 1).is_ok());
    let r: LoadCellConfigResult = reply(&mut d, LoadCellConfigEp::REQ_ID, &cfg());
    assert_eq!(r, Err(LoadCellError::Armed));
}

#[test]
fn a_reconfiguration_drops_readings_of_the_old_generation() {
    let mut d = dev(1);
    let g1 = configure(&mut d);
    let g2 = configure(&mut d);
    assert_ne!(g1, g2);
    let now = d.hal().now;
    for v in [TARE, TARE + 1, TARE - 1] {
        d.load_cell_sample(0, g1, now, LoadCellReading::Raw(v));
    }
    assert_eq!(arm(&mut d, 1), Err(GroupError::LoadCellNotReady));
    for v in [TARE, TARE + 1, TARE - 1] {
        d.load_cell_sample(0, g2, now, LoadCellReading::Raw(v));
    }
    assert!(arm(&mut d, 1).is_ok());
}

#[test]
fn filtered_force_fires_after_count_samples_and_stops_on_the_same_poll() {
    let mut d = dev(1);
    configure(&mut d);
    settle(&mut d, TARE);
    join(&mut d);
    arm(&mut d, 2).unwrap();
    stream(&mut d);
    let mut o = Out::default();
    tick(&mut d, &mut o, 30);
    // One spike past the threshold: the median never shows it.
    sample(&mut d, TARE + 100_000);
    tick(&mut d, &mut o, 10);
    sample(&mut d, TARE + 1000);
    tick(&mut d, &mut o, 10);
    // Median of (+1000, spike, +31000) = +31000: the first filtered
    // sample past the threshold starts the run.
    let first = d.hal().now - 25;
    sample(&mut d, TARE + 31_000);
    tick(&mut d, &mut o, 10);
    assert!(o.take::<Triggered>(TriggeredTopic::TOPIC_ID).is_empty());
    let moved = d.hal().steps[0];
    assert!(moved > 0);
    sample(&mut d, TARE + 32_000);
    tick(&mut d, &mut o, 1);
    let t: Vec<Triggered> = o.take(TriggeredTopic::TOPIC_ID);
    assert_eq!(t.len(), 1);
    assert_eq!(
        t[0].tick, first,
        "trigger tick = first filtered sample of the run"
    );
    let s: Vec<GroupStopped> = o.take(GroupStoppedTopic::TOPIC_ID);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].cause, StopCause::LocalTrigger);
    let at = d.hal().steps[0];
    tick(&mut d, &mut o, 50);
    assert_eq!(d.hal().steps[0], at, "no step after the trigger");
    assert!(d.fault().is_none());
}

#[test]
fn the_wrong_direction_never_triggers_but_either_does() {
    let mut d = dev(1);
    configure(&mut d);
    settle(&mut d, TARE);
    arm(&mut d, 1).unwrap();
    let mut o = Out::default();
    for _ in 0..5 {
        sample(&mut d, TARE - 100_000);
        tick(&mut d, &mut o, 10);
    }
    assert!(o.take::<Triggered>(TriggeredTopic::TOPIC_ID).is_empty());
    assert!(d.fault().is_none());
    let mut d = dev(1);
    configure(&mut d);
    settle(&mut d, TARE);
    arm_with(&mut d, LoadCellDirection::Either, 30_000, 150_000, 1).unwrap();
    settle(&mut d, TARE - 40_000);
    tick(&mut d, &mut o, 1);
    assert_eq!(o.take::<Triggered>(TriggeredTopic::TOPIC_ID).len(), 1);
}

fn armed_moving(direction: LoadCellDirection) -> (Dev, Out) {
    let mut d = dev(1);
    configure(&mut d);
    settle(&mut d, TARE);
    join(&mut d);
    // A threshold that fires only with two in a row, so a single
    // over-threshold sample leaves room for the limit to act.
    arm_with(&mut d, direction, 30_000, 150_000, 1).unwrap();
    stream(&mut d);
    let mut o = Out::default();
    tick(&mut d, &mut o, 30);
    assert!(d.hal().steps[0] > 0);
    (d, o)
}

fn assert_load_cell_fault(d: &mut Dev, o: &mut Out, code: FaultCode) -> Fault {
    let f: Vec<Fault> = o.take(FaultTopic::TOPIC_ID);
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(f[0].code, code);
    assert_eq!(f[0].source, FaultSource::LoadCell(0));
    assert_eq!(f[0].severity, Severity::StopMotion);
    assert!(o.take::<Triggered>(TriggeredTopic::TOPIC_ID).is_empty());
    let s: Vec<GroupStopped> = o.take(GroupStoppedTopic::TOPIC_ID);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].cause, StopCause::LoadCellFault);
    let at = d.hal().steps[0];
    tick(d, o, 50);
    assert_eq!(d.hal().steps[0], at, "stopped");
    assert!(d.fault().is_some());
    f[0]
}

#[test]
fn the_force_limit_stops_and_faults_either_way() {
    // Pressing far past the limit in the trigger's own direction at once
    // (a step the median passes on its second sample) is a limit fault,
    // not a trigger; so is a force the wrong way.
    for (direction, v) in [
        (LoadCellDirection::Positive, TARE + 160_000),
        (LoadCellDirection::Positive, TARE - 160_000),
        (LoadCellDirection::Negative, TARE + 160_000),
    ] {
        let (mut d, mut o) = armed_moving(direction);
        sample(&mut d, v);
        sample(&mut d, v);
        tick(&mut d, &mut o, 1);
        let f = assert_load_cell_fault(&mut d, &mut o, FaultCode::LoadCellForceLimit);
        assert_eq!(f.detail, 160_000);
    }
}

#[test]
fn a_failed_reading_while_armed_stops_and_faults() {
    for f in [LoadCellFailure::NoDataReady, LoadCellFailure::DoutStuckLow] {
        let (mut d, mut o) = armed_moving(LoadCellDirection::Positive);
        failed(&mut d, f);
        tick(&mut d, &mut o, 1);
        let fault = assert_load_cell_fault(&mut d, &mut o, FaultCode::LoadCellError);
        assert_eq!(fault.detail, f.code());
    }
    for (v, f) in [
        (LOAD_CELL_RAW_MAX, LoadCellFailure::SaturatedHigh),
        (LOAD_CELL_RAW_MIN, LoadCellFailure::SaturatedLow),
    ] {
        let (mut d, mut o) = armed_moving(LoadCellDirection::Either);
        sample(&mut d, v);
        tick(&mut d, &mut o, 1);
        let fault = assert_load_cell_fault(&mut d, &mut o, FaultCode::LoadCellError);
        assert_eq!(fault.detail, f.code());
    }
    // A chip that reads the same value every time (DOUT held by a
    // pull-down reads all zeros).
    let (mut d, mut o) = armed_moving(LoadCellDirection::Positive);
    for _ in 0..LOAD_CELL_STUCK_SAMPLES {
        sample(&mut d, TARE);
        tick(&mut d, &mut o, 1);
    }
    let fault = assert_load_cell_fault(&mut d, &mut o, FaultCode::LoadCellError);
    assert_eq!(fault.detail, LoadCellFailure::Stuck.code());
}

#[test]
fn no_fresh_sample_while_armed_stops_and_faults() {
    let (mut d, mut o) = armed_moving(LoadCellDirection::Positive);
    // The last sample is 30 + 25 ticks old; stale at 140.
    tick(&mut d, &mut o, 80);
    assert!(d.fault().is_none());
    tick(&mut d, &mut o, 10);
    assert_load_cell_fault(&mut d, &mut o, FaultCode::LoadCellStale);
}

#[test]
fn stream_batches_carry_raw_samples_and_are_rate_bounded() {
    let mut d = dev(1);
    configure(&mut d);
    let r: LoadCellStreamResult = reply(
        &mut d,
        LoadCellStreamEp::REQ_ID,
        &LoadCellStream {
            load_cell: 0,
            decimate: 1,
        },
    );
    r.unwrap();
    let mut o = Out::default();
    // 8 samples within one batch interval (15 ms = 150 ticks): one batch
    // goes, the next waits for the bound.
    for i in 0..8 {
        sample(&mut d, 1000 + i);
        tick(&mut d, &mut o, 10);
    }
    let b: Vec<LoadCellBatch> = o.take(LoadCellTopic::TOPIC_ID);
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].count, 4);
    // Raw, not filtered: every value as pushed.
    let v: Vec<LoadCellReading> = b[0].samples.iter().map(|s| s.reading).collect();
    assert_eq!(
        v,
        (1000..1004).map(LoadCellReading::Raw).collect::<Vec<_>>()
    );
    tick(&mut d, &mut o, 200);
    let b: Vec<LoadCellBatch> = o.take(LoadCellTopic::TOPIC_ID);
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].samples[0].reading, LoadCellReading::Raw(1004));
}

#[test]
fn nothing_is_armed_or_triggered_before_the_median_window_is_full() {
    // A spike as the second reading after the configuration must not fire
    // a trigger with `count` 1: the filter has no value until three
    // readings are in, so arming waits for them.
    let mut d = dev(1);
    configure(&mut d);
    sample(&mut d, TARE);
    assert_eq!(arm(&mut d, 1), Err(GroupError::LoadCellNotReady));
    sample(&mut d, TARE + 100_000 - 1);
    assert_eq!(arm(&mut d, 1), Err(GroupError::LoadCellNotReady));
    sample(&mut d, TARE + 1);
    join(&mut d);
    // Median of (TARE, spike, TARE + 1): TARE + 1.
    arm(&mut d, 1).unwrap();
    stream(&mut d);
    let mut o = Out::default();
    tick(&mut d, &mut o, 10);
    assert!(o.take::<Triggered>(TriggeredTopic::TOPIC_ID).is_empty());
    assert!(d.fault().is_none());
}

#[test]
fn a_failed_reading_overwritten_before_the_motion_tick_still_faults() {
    // A failure followed by a good reading before M looks: the filter
    // restarted, so M finds no filtered value and faults all the same.
    let (mut d, mut o) = armed_moving(LoadCellDirection::Positive);
    failed(&mut d, LoadCellFailure::NoDataReady);
    sample(&mut d, TARE);
    tick(&mut d, &mut o, 1);
    let f = assert_load_cell_fault(&mut d, &mut o, FaultCode::LoadCellError);
    assert_eq!(f.detail, u32::MAX);
}

#[test]
fn a_frozen_value_below_the_threshold_faults_within_the_stuck_count() {
    let (mut d, mut o) = armed_moving(LoadCellDirection::Positive);
    let mut n = 0;
    while n < 40 {
        sample(&mut d, TARE + 7);
        tick(&mut d, &mut o, 1);
        n += 1;
        if d.fault().is_some() {
            break;
        }
    }
    assert_eq!(n, u32::from(LOAD_CELL_STUCK_SAMPLES));
    let f = assert_load_cell_fault(&mut d, &mut o, FaultCode::LoadCellError);
    assert_eq!(f.detail, LoadCellFailure::Stuck.code());
}

#[test]
fn a_stuck_or_saturated_reading_restarts_the_median_window() {
    // After a classified failure the next filtered value comes from three
    // fresh readings, never from the failed ones: a cell frozen below the
    // threshold while pressed must not arm on its stale value.
    let mut d = dev(1);
    configure(&mut d);
    for _ in 0..LOAD_CELL_STUCK_SAMPLES {
        sample(&mut d, TARE + 50_000);
    }
    join(&mut d);
    assert_eq!(arm(&mut d, 1), Err(GroupError::LoadCellNotReady));
    sample(&mut d, TARE);
    assert_eq!(arm(&mut d, 1), Err(GroupError::LoadCellNotReady));
    sample(&mut d, TARE + 1);
    assert_eq!(arm(&mut d, 1), Err(GroupError::LoadCellNotReady));
    sample(&mut d, TARE - 1);
    arm(&mut d, 1).unwrap();

    let mut d = dev(1);
    configure(&mut d);
    settle(&mut d, TARE);
    sample(&mut d, LOAD_CELL_RAW_MAX);
    sample(&mut d, TARE);
    join(&mut d);
    assert_eq!(arm(&mut d, 1), Err(GroupError::LoadCellNotReady));
    sample(&mut d, TARE + 1);
    assert_eq!(arm(&mut d, 1), Err(GroupError::LoadCellNotReady));
    sample(&mut d, TARE + 2);
    arm(&mut d, 1).unwrap();
}

#[test]
fn a_value_that_stays_frozen_keeps_reporting_stuck() {
    let mut d = dev(1);
    configure(&mut d);
    for _ in 0..LOAD_CELL_STUCK_SAMPLES + 3 {
        sample(&mut d, TARE + 9);
    }
    join(&mut d);
    assert_eq!(arm(&mut d, 1), Err(GroupError::LoadCellNotReady));
}
