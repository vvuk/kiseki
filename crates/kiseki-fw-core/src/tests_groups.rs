// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Stop groups, triggers and keepalive.
extern crate std;
use super::*;
use kiseki_motion_eval::ONE;
use std::vec::Vec;

const BUF: usize = 255;
const MT: u32 = 10;

#[derive(Default, Debug)]
struct Mock {
    now: Tick,
    steps: [i64; 3],
    inputs: [bool; 2],
    pulls: [Option<InputPull>; 2],
    /// `StepOutput::step_lead` (0: the burst output).
    lead: u32,
    /// `Clock::tick_time` when set (the scheduled tick time); `None`: `now`.
    tick_at: Option<Tick>,
    /// `Clock::keepalive_lost` calls.
    lost: Vec<KeepaliveLost>,
}

impl Clock for Mock {
    fn now(&self) -> Tick {
        self.now
    }
    fn tick_time(&self) -> Tick {
        self.tick_at.unwrap_or(self.now)
    }
    fn keepalive_lost(&mut self, l: &KeepaliveLost) {
        self.lost.push(*l);
    }
    fn link_counters(&mut self) -> LinkStats {
        LinkStats {
            line_framing: 3,
            frames_dropped: 2,
            rx_gap_max: 9,
            ..LinkStats::default()
        }
    }
}
impl Pins for Mock {
    fn pin_count(&self) -> u8 {
        0
    }
    fn toggle(&mut self, _pin: u8) {}
    fn input_count(&self) -> u8 {
        2
    }
    fn read_input(&mut self, i: u8) -> bool {
        self.inputs[usize::from(i)]
    }
    fn configure_input(&mut self, i: u8, pull: Option<InputPull>) -> bool {
        self.pulls[usize::from(i)] = pull;
        true
    }
}
impl StepOutput for Mock {
    fn step(&mut self, motor: u8, steps: i32) {
        self.steps[usize::from(motor)] += i64::from(steps);
    }
    fn step_lead(&self) -> u32 {
        self.lead
    }
}
impl DeviceIdentity for Mock {}
impl crate::EddyProbes for Mock {}
impl crate::LoadCells for Mock {}
impl crate::Leds for Mock {}
impl crate::Accelerometers for Mock {}
impl Thermal for Mock {}
impl Sensors for Mock {
    fn sensor_count(&self) -> u8 {
        0
    }
    fn read(&mut self, _s: u8) -> u16 {
        0
    }
}

struct Out(Vec<Vec<u8>>, [u8; BUF], bool);
impl Default for Out {
    fn default() -> Self {
        Self(Vec::new(), [0; BUF], false)
    }
}
impl Outbox for Out {
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull> {
        if self.2 {
            return Err(OutboxFull);
        }
        Ok(&mut self.1)
    }
    fn commit(&mut self, len: usize) {
        self.0.push(self.1[..len].to_vec());
    }
}
impl Out {
    fn take<T: for<'a> serde::Deserialize<'a>>(&mut self, key: WireKey) -> Vec<T> {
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

type Dev = Device<Mock, 3, 4, 0>;

fn dev() -> Dev {
    let mut d = Device::new(
        Mock::default(),
        Config {
            board_hash: 0,
            link: LinkKind::Virtual,
            tick_rate_hz: 10_000, // 1 ms = 10 ticks: smallest alive interval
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
    for motor in 0..3 {
        d.motor_enable(MotorEnable {
            motor,
            enable: true,
        })
        .unwrap();
    }
    for input in 0..2 {
        d.configure_input(InputConfig {
            input,
            pull: Some(InputPull::Up),
            stop: None,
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

fn reply<T: for<'a> serde::Deserialize<'a>>(
    d: &mut Dev,
    key: WireKey,
    resp: WireKey,
    body: &impl Serialize,
) -> T {
    let mut o = Out::default();
    send(d, &mut o, key, body);
    let mut v: Vec<T> = o.take(resp);
    assert_eq!(v.len(), 1);
    v.remove(0)
}

const G: GroupRef = GroupRef { group: 1, seq: 7 };

fn join(d: &mut Dev, g: GroupRef, motors: u8, keepalive: u32) -> JoinResult {
    let j = GroupJoin {
        group: g,
        motors,
        keepalive_ticks: keepalive,
    };
    reply(d, GroupJoinEp::REQ_ID, GroupJoinEp::RESP_ID, &j)
}

fn arm(d: &mut Dev, g: GroupRef, input: u8, min_ticks: u32, alive: u32) -> ArmResult {
    let a = TriggerArm {
        group: g,
        condition: TriggerCondition::Digital {
            input,
            level: true,
            min_ticks,
        },
        alive_ticks: alive,
    };
    reply(d, TriggerArmEp::REQ_ID, TriggerArmEp::RESP_ID, &a)
}

fn disarm(d: &mut Dev, g: GroupRef) -> DisarmAck {
    reply(d, GroupDisarmEp::REQ_ID, GroupDisarmEp::RESP_ID, &g)
}

fn start_req(motor: u8, start: Tick) -> StreamStart {
    let w = kiseki_motion_eval::Segment::from_internal(1000, ONE, 0, 0);
    StreamStart {
        motor,
        seq: 0,
        start,
        end: false,
        segment: WireSegment {
            duration: 1000,
            d1: w.d1,
            d2: 0,
            d3: 0,
        },
    }
}

/// Start a long 1 µstep/tick stream on `motor` at `start`.
fn stream(d: &mut Dev, motor: u8, start: Tick) {
    let w = kiseki_motion_eval::Segment::from_internal(1000, ONE, 0, 0);
    let s = StreamStart {
        motor,
        seq: 0,
        start,
        end: false,
        segment: WireSegment {
            duration: 1000,
            d1: w.d1,
            d2: 0,
            d3: 0,
        },
    };
    let r: EnqueueResult = reply(d, StartStream::REQ_ID, StartStream::RESP_ID, &s);
    r.unwrap();
}

fn advance(d: &mut Dev, out: &mut Out, to: Tick) {
    while d.hal().now != to {
        d.hal_mut().now = d.hal().now.wrapping_add(1);
        d.tick(out);
    }
}

fn pos(d: &Dev, motor: u8) -> PositionReport {
    d.position(motor).unwrap()
}

#[test]
fn capabilities_report_inputs_and_groups() {
    let d = dev();
    let c = d.capabilities();
    assert_eq!((c.inputs, c.groups), (2, MAX_GROUPS as u8));
}

#[test]
fn local_trigger_stops_all_members_on_the_same_tick() {
    let mut d = dev();
    let mut o = Out::default();
    join(&mut d, G, 0b011, 0).unwrap();
    arm(&mut d, G, 0, 0, 0).unwrap();
    for m in 0..3 {
        stream(&mut d, m, 1000);
    }
    advance(&mut d, &mut o, 1234);
    d.hal_mut().inputs[0] = true;
    advance(&mut d, &mut o, 1235);
    let t: Vec<Triggered> = o.take(TriggeredTopic::TOPIC_ID);
    assert_eq!(
        t,
        [Triggered {
            group: G,
            tick: 1235
        }]
    );
    let s: Vec<GroupStopped> = o.take(GroupStoppedTopic::TOPIC_ID);
    assert_eq!(
        s,
        [GroupStopped {
            group: G,
            tick: 1235,
            cause: StopCause::LocalTrigger,
            alives: 0,
            last_alive: 0,
            deadline: 0,
        }]
    );
    advance(&mut d, &mut o, 1400);
    let (p0, p1, p2) = (pos(&d, 0), pos(&d, 1), pos(&d, 2));
    // Samples at 1000, 1010, .., 1230: 24 samples, none after the trigger.
    assert_eq!((p0.stream_ticks, p1.stream_ticks), (24, 24));
    assert_eq!(p0.position, 24 * ONE as i128);
    assert!(!p0.moving && !p1.moving);
    // The motor outside the group keeps running.
    assert!(p2.moving);
    assert_eq!(p2.stream_ticks, 41);
    assert!(d.fault().is_none());
    // Disarm reports what happened.
    let a = disarm(&mut d, G);
    assert_eq!(a.triggered, Some(1235));
    assert_eq!(a.stopped, Some((1235, StopCause::LocalTrigger)));
    // ... once.
    assert_eq!(disarm(&mut d, G).triggered, None);
}

#[test]
fn min_duration_filter_reports_first_tick_of_run() {
    let mut d = dev();
    let mut o = Out::default();
    join(&mut d, G, 0b001, 0).unwrap();
    arm(&mut d, G, 1, 20, 0).unwrap();
    stream(&mut d, 0, 1000);
    // A 10-tick glitch is filtered.
    d.hal_mut().inputs[1] = true;
    advance(&mut d, &mut o, 1010);
    d.hal_mut().inputs[1] = false;
    advance(&mut d, &mut o, 1100);
    assert!(o.take::<Triggered>(TriggeredTopic::TOPIC_ID).is_empty());
    d.hal_mut().inputs[1] = true;
    advance(&mut d, &mut o, 1119);
    assert!(o.take::<Triggered>(TriggeredTopic::TOPIC_ID).is_empty());
    advance(&mut d, &mut o, 1121);
    let t: Vec<Triggered> = o.take(TriggeredTopic::TOPIC_ID);
    assert_eq!(
        t,
        [Triggered {
            group: G,
            tick: 1101
        }]
    );
    let s: Vec<GroupStopped> = o.take(GroupStoppedTopic::TOPIC_ID);
    assert_eq!(s[0].tick, 1121);
}

#[test]
fn already_triggered_at_arm() {
    let mut d = dev();
    d.hal_mut().inputs[0] = true;
    assert_eq!(arm(&mut d, G, 0, 0, 0), Err(GroupError::AlreadyTriggered));
    assert_eq!(arm(&mut d, G, 5, 0, 0), Err(GroupError::NoSuchInput));
    assert_eq!(disarm(&mut d, G).triggered, None);
}

#[test]
fn join_validation_and_slots() {
    let mut d = dev();
    assert_eq!(join(&mut d, G, 0, 0), Err(GroupError::NoSuchMotor));
    assert_eq!(join(&mut d, G, 0b1000, 0), Err(GroupError::NoSuchMotor));
    join(&mut d, G, 0b001, 0).unwrap();
    let g2 = GroupRef { group: 2, seq: 0 };
    assert_eq!(
        join(&mut d, g2, 0b001, 0),
        Err(GroupError::MotorInOtherGroup)
    );
    join(&mut d, g2, 0b010, 0).unwrap();
    let g3 = GroupRef { group: 3, seq: 0 };
    assert_eq!(join(&mut d, g3, 0b100, 0), Err(GroupError::NoSlot));
    // Another seq on an armed group id is refused, not silently replaced.
    let g1b = GroupRef { group: 1, seq: 8 };
    assert_eq!(join(&mut d, g1b, 0b100, 0), Err(GroupError::GroupBusy));
    assert_eq!(arm(&mut d, g1b, 0, 0, 0), Err(GroupError::GroupBusy));
    disarm(&mut d, G);
    join(&mut d, g1b, 0b100, 0).unwrap();
}

#[test]
fn relayed_stop_is_idempotent_and_ignores_stale_seq() {
    let mut d = dev();
    let mut o = Out::default();
    join(&mut d, G, 0b001, 1000).unwrap();
    send(&mut d, &mut o, GroupAliveTopic::TOPIC_ID, &G);
    stream(&mut d, 0, 1000);
    advance(&mut d, &mut o, 1100);
    // Stale seq and unknown group: ignored.
    send(
        &mut d,
        &mut o,
        GroupStopTopic::TOPIC_ID,
        &GroupRef { group: 1, seq: 6 },
    );
    send(
        &mut d,
        &mut o,
        GroupStopTopic::TOPIC_ID,
        &GroupRef { group: 9, seq: 7 },
    );
    assert!(pos(&d, 0).moving);
    send(&mut d, &mut o, GroupStopTopic::TOPIC_ID, &G);
    let p = pos(&d, 0);
    assert!(!p.moving);
    assert_eq!(p.stream_ticks, 11);
    let s: Vec<GroupStopped> = o.take(GroupStoppedTopic::TOPIC_ID);
    assert_eq!(
        s,
        [GroupStopped {
            group: G,
            tick: 1100,
            cause: StopCause::StopMessage,
            alives: 1,
            last_alive: 1000,
            deadline: 2000,
        }]
    );
    // Duplicate: no second report, no fault, no reply.
    advance(&mut d, &mut o, 1105);
    assert_eq!(o.take::<Credit>(CreditTopic::TOPIC_ID).len(), 1);
    send(&mut d, &mut o, GroupStopTopic::TOPIC_ID, &G);
    assert!(o.0.is_empty(), "{:?}", o.0);
    assert!(d.fault().is_none());
    // Disarm after stop; a late stop after disarm is ignored too.
    assert_eq!(
        disarm(&mut d, G).stopped,
        Some((1100, StopCause::StopMessage))
    );
    o.0.clear();
    stream(&mut d, 0, 1200);
    send(&mut d, &mut o, GroupStopTopic::TOPIC_ID, &G);
    assert!(pos(&d, 0).moving);
}

/// A segment is missing when the group stops (its trigger, a relayed stop,
/// a lost keepalive): neither the segment sent again nor the stream's start
/// moves the motor.
#[test]
fn a_group_stop_while_a_segment_is_missing() {
    #[derive(Debug, PartialEq)]
    enum By {
        Trigger,
        Relay,
        Keepalive,
    }
    for by in [By::Trigger, By::Relay, By::Keepalive] {
        let mut d = dev();
        let mut o = Out::default();
        let keepalive = if by == By::Keepalive { 500 } else { 0 };
        join(&mut d, G, 0b001, keepalive).unwrap();
        arm(&mut d, G, 0, 0, 0).unwrap();
        if by == By::Keepalive {
            send(&mut d, &mut o, GroupAliveTopic::TOPIC_ID, &G);
        }
        stream(&mut d, 0, 1100);
        let segment = start_req(0, 0).segment;
        let enq = |d: &mut Dev, seq| -> EnqueueResult {
            let s = EnqueueSegment {
                motor: 0,
                seq,
                segment,
            };
            reply(d, Enqueue::REQ_ID, Enqueue::RESP_ID, &s)
        };
        let gap = EnqueueError::SequenceGap {
            expected: 1,
            got: 2,
        };
        assert_eq!(enq(&mut d, 2), Err(gap), "{by:?}");
        advance(&mut d, &mut o, 1300);
        assert!(pos(&d, 0).moving, "{by:?}");
        match by {
            By::Trigger => d.hal_mut().inputs[0] = true,
            By::Relay => send(&mut d, &mut o, GroupStopTopic::TOPIC_ID, &G),
            By::Keepalive => {}
        }
        advance(&mut d, &mut o, 1600);
        let p = pos(&d, 0);
        assert!(!p.moving, "{by:?}: {p:?}");
        let want = Err(match by {
            By::Keepalive => EnqueueError::Faulted,
            _ => EnqueueError::GroupStopped,
        });
        for seq in [1, 2, 0] {
            assert_eq!(enq(&mut d, seq), want, "{by:?} {seq}");
        }
        let start = start_req(0, 1700);
        let r: EnqueueResult = reply(&mut d, StartStream::REQ_ID, StartStream::RESP_ID, &start);
        assert_eq!(r, want, "{by:?}");
        advance(&mut d, &mut o, 3000);
        assert_eq!(pos(&d, 0).position, p.position, "{by:?}");
    }
}

#[test]
fn stop_with_idle_members_is_reported() {
    let mut d = dev();
    let mut o = Out::default();
    join(&mut d, G, 0b001, 0).unwrap();
    send(&mut d, &mut o, GroupStopTopic::TOPIC_ID, &G);
    let s: Vec<GroupStopped> = o.take(GroupStoppedTopic::TOPIC_ID);
    assert_eq!(s.len(), 1);
}

#[test]
fn keepalive_expiry_stops_group_and_faults() {
    let mut d = dev();
    let mut o = Out::default();
    join(&mut d, G, 0b001, 100).unwrap();
    // No stream before the first keepalive, and no deadline running.
    let s = start_req(0, 1000);
    let r: EnqueueResult = reply(&mut d, StartStream::REQ_ID, StartStream::RESP_ID, &s);
    assert_eq!(r, Err(EnqueueError::GroupNotArmed));
    advance(&mut d, &mut o, 1000);
    send(&mut d, &mut o, GroupAliveTopic::TOPIC_ID, &G);
    stream(&mut d, 0, 1000);
    // Renewals keep it alive (stale seq does not renew).
    for t in [1080, 1160, 1240] {
        advance(&mut d, &mut o, t);
        send(&mut d, &mut o, GroupAliveTopic::TOPIC_ID, &G);
        send(
            &mut d,
            &mut o,
            GroupAliveTopic::TOPIC_ID,
            &GroupRef { group: 1, seq: 0 },
        );
    }
    advance(&mut d, &mut o, 1340);
    assert!(pos(&d, 0).moving);
    advance(&mut d, &mut o, 1341);
    assert!(!pos(&d, 0).moving);
    let f = d.fault().unwrap();
    assert_eq!(
        (f.code, f.source, f.detail),
        (FaultCode::KeepaliveLost, FaultSource::Group(1), 7)
    );
    let s: Vec<GroupStopped> = o.take(GroupStoppedTopic::TOPIC_ID);
    // The report says what the device saw: four alives taken (the stale
    // seq is not this arming's), the last at 1240, the deadline 100 later,
    // stopped at the first tick past it.
    assert_eq!(
        s,
        [GroupStopped {
            group: G,
            tick: 1341,
            cause: StopCause::KeepaliveLost,
            alives: 4,
            last_alive: 1240,
            deadline: 1340,
        }]
    );
    assert_eq!(
        d.hal().lost,
        [KeepaliveLost {
            group: G,
            alives: 4,
            last_alive: 1240,
            deadline: 1340,
            expired: 1341,
        }]
    );
    let f: Vec<Fault> = o.take(FaultTopic::TOPIC_ID);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].tick, 1341);
    // The link counters: the board's, plus fw-core's three alives for an
    // arming it does not hold.
    let l: LinkStats = reply(&mut d, LinkStatsEp::REQ_ID, LinkStatsEp::RESP_ID, &());
    assert_eq!(
        l,
        LinkStats {
            line_framing: 3,
            frames_dropped: 2,
            rx_gap_max: 9,
            alive_unmatched: 3,
            ..LinkStats::default()
        }
    );
    // Faulted: no new arming until cleared, but disarm works.
    assert_eq!(join(&mut d, G, 1, 0), Err(GroupError::Faulted));
    assert_eq!(
        disarm(&mut d, G).stopped.unwrap().1,
        StopCause::KeepaliveLost
    );
}

#[test]
fn alive_messages_at_interval() {
    let mut d = dev();
    let mut o = Out::default();
    arm(&mut d, G, 0, 0, 50).unwrap();
    advance(&mut d, &mut o, 1201);
    let a: Vec<GroupRef> = o.take(TriggerAliveTopic::TOPIC_ID);
    assert_eq!(a.len(), 5); // 1000, 1050, .., 1200
    // Outbox full: the alive is kept and goes out when space returns.
    o.2 = true;
    advance(&mut d, &mut o, 1260);
    o.2 = false;
    advance(&mut d, &mut o, 1261);
    assert_eq!(o.take::<GroupRef>(TriggerAliveTopic::TOPIC_ID).len(), 1);
    // A trigger report that could not be sent is retried.
    o.2 = true;
    d.hal_mut().inputs[0] = true;
    advance(&mut d, &mut o, 1270);
    o.2 = false;
    advance(&mut d, &mut o, 1271);
    let t: Vec<Triggered> = o.take(TriggeredTopic::TOPIC_ID);
    assert_eq!(
        t,
        [Triggered {
            group: G,
            tick: 1262
        }]
    );
}

#[test]
fn halt_disarms_everything() {
    let mut d = dev();
    let mut o = Out::default();
    join(&mut d, G, 0b001, 100).unwrap();
    arm(&mut d, G, 0, 0, 10).unwrap();
    send(&mut d, &mut o, HaltEp::REQ_ID, &Halt);
    advance(&mut d, &mut o, 2000);
    assert!(d.fault().is_none());
    assert!(o.take::<GroupRef>(TriggerAliveTopic::TOPIC_ID).is_empty());
}

#[test]
fn trigger_before_stream_start_discards_queue() {
    let mut d = dev();
    let mut o = Out::default();
    join(&mut d, G, 0b001, 0).unwrap();
    arm(&mut d, G, 0, 0, 0).unwrap();
    stream(&mut d, 0, 1100);
    d.hal_mut().inputs[0] = true;
    advance(&mut d, &mut o, 1050);
    let p = pos(&d, 0);
    assert!(!p.moving);
    assert_eq!((p.stream_ticks, p.position), (0, 0));
    assert!(!d.motor_busy(0));
}

#[test]
fn garbage_topic_bodies_are_counted() {
    let mut d = dev();
    let mut o = Out::default();
    send(&mut d, &mut o, GroupStopTopic::TOPIC_ID, &[1u8, 2, 3, 4]);
    send(&mut d, &mut o, GroupAliveTopic::TOPIC_ID, &());
    assert!(o.0.is_empty());
    assert_eq!(d.counters().bad_messages, 2);
}

#[test]
fn stopped_group_blocks_new_streams_until_disarm() {
    let mut d = dev();
    let mut o = Out::default();
    join(&mut d, G, 0b001, 0).unwrap();
    // The stop arrives before the stream start (relay faster than enqueue).
    send(&mut d, &mut o, GroupStopTopic::TOPIC_ID, &G);
    let w = kiseki_motion_eval::Segment::from_internal(10, ONE, 0, 0);
    let s = StreamStart {
        motor: 0,
        seq: 0,
        start: 1100,
        end: false,
        segment: WireSegment {
            duration: 10,
            d1: w.d1,
            d2: 0,
            d3: 0,
        },
    };
    let r: EnqueueResult = reply(&mut d, StartStream::REQ_ID, StartStream::RESP_ID, &s);
    assert_eq!(r, Err(EnqueueError::GroupStopped));
    // Motors outside the group are not affected.
    stream(&mut d, 1, 1100);
    disarm(&mut d, G);
    stream(&mut d, 0, 1100);
}

#[test]
fn trigger_wins_over_keepalive_expiry_in_the_same_tick() {
    let mut d = dev();
    let mut o = Out::default();
    join(&mut d, G, 0b001, 100).unwrap();
    arm(&mut d, G, 0, 0, 0).unwrap();
    send(&mut d, &mut o, GroupAliveTopic::TOPIC_ID, &G);
    stream(&mut d, 0, 1000);
    advance(&mut d, &mut o, 1100); // deadline 1100: expires at 1101
    d.hal_mut().inputs[0] = true;
    advance(&mut d, &mut o, 1101);
    assert!(d.fault().is_none());
    let s: Vec<GroupStopped> = o.take(GroupStoppedTopic::TOPIC_ID);
    assert_eq!(s[0].cause, StopCause::LocalTrigger);
}

#[test]
fn tick_parameters_are_bounded() {
    let mut d = dev();
    let big = i32::MAX as u32 + 1;
    assert_eq!(join(&mut d, G, 1, big), Err(GroupError::BadParameter));
    assert_eq!(arm(&mut d, G, 0, big, 0), Err(GroupError::BadParameter));
    assert_eq!(
        arm(&mut d, G, 0, u32::MAX, 0),
        Err(GroupError::BadParameter)
    );
    assert_eq!(arm(&mut d, G, 0, 0, big), Err(GroupError::BadParameter));
    // Below 1 ms (10 ticks at 10 kHz) would flood the link.
    assert_eq!(arm(&mut d, G, 0, 0, 9), Err(GroupError::BadParameter));
    arm(&mut d, G, 0, i32::MAX as u32, 10).unwrap();
}

#[test]
fn disarm_while_moving_stops_the_members() {
    let mut d = dev();
    let mut o = Out::default();
    join(&mut d, G, 0b011, 0).unwrap();
    arm(&mut d, G, 0, 0, 0).unwrap();
    stream(&mut d, 0, 1000);
    stream(&mut d, 2, 1000);
    advance(&mut d, &mut o, 1100);
    let a = disarm(&mut d, G);
    assert_eq!(a.stopped, Some((1100, StopCause::Disarm)));
    assert!(!pos(&d, 0).moving);
    assert!(pos(&d, 2).moving, "non-member untouched");
}

#[test]
fn fired_trigger_repeats_triggered_instead_of_alive() {
    let mut d = dev();
    let mut o = Out::default();
    arm(&mut d, G, 0, 0, 20).unwrap();
    advance(&mut d, &mut o, 1050);
    assert_eq!(o.take::<GroupRef>(TriggerAliveTopic::TOPIC_ID).len(), 3);
    d.hal_mut().inputs[0] = true;
    advance(&mut d, &mut o, 1051);
    advance(&mut d, &mut o, 1200);
    assert!(o.take::<GroupRef>(TriggerAliveTopic::TOPIC_ID).is_empty());
    let t: Vec<Triggered> = o.take(TriggeredTopic::TOPIC_ID);
    // First report plus one repeat per 20-tick interval.
    assert!(t.len() >= 7, "{}", t.len());
    assert!(t.iter().all(|t| t.tick == 1051));
}

#[test]
fn fresh_join_resets_a_stale_stopped_arming() {
    let mut d = dev();
    let mut o = Out::default();
    join(&mut d, G, 0b001, 0).unwrap();
    send(&mut d, &mut o, GroupStopTopic::TOPIC_ID, &G);
    // Never disarmed; the same (group, seq) is joined again.
    join(&mut d, G, 0b001, 0).unwrap();
    arm(&mut d, G, 0, 0, 0).unwrap();
    stream(&mut d, 0, 1000);
    assert!(pos(&d, 0).moving || d.motor_busy(0));
}

#[test]
fn membership_conflicts_are_refused() {
    let mut d = dev();
    let mut o = Out::default();
    join(&mut d, G, 0b001, 0).unwrap();
    send(&mut d, &mut o, GroupStopTopic::TOPIC_ID, &G);
    // Motor 0 is still in a stopped, undisarmed group.
    let g2 = GroupRef { group: 2, seq: 0 };
    assert_eq!(
        join(&mut d, g2, 0b001, 0),
        Err(GroupError::MotorInOtherGroup)
    );
    // A busy motor cannot join.
    stream(&mut d, 1, 1000);
    assert_eq!(join(&mut d, g2, 0b010, 0), Err(GroupError::MotorBusy));
}

#[test]
fn group_without_keepalive_needs_its_trigger_here() {
    let mut d = dev();
    join(&mut d, G, 0b001, 0).unwrap();
    let r: EnqueueResult = reply(
        &mut d,
        StartStream::REQ_ID,
        StartStream::RESP_ID,
        &start_req(0, 1000),
    );
    assert_eq!(r, Err(EnqueueError::GroupNotArmed));
    arm(&mut d, G, 0, 0, 0).unwrap();
    stream(&mut d, 0, 1000);
}

// Regression tests from the second review.

#[test]
fn rejoin_of_a_live_arming_is_refused_and_keepalive_stays() {
    for ka in [0u32, 100] {
        let mut d = dev();
        let mut o = Out::default();
        join(&mut d, G, 0b001, 100).unwrap();
        send(&mut d, &mut o, GroupAliveTopic::TOPIC_ID, &G);
        stream(&mut d, 0, 1000);
        advance(&mut d, &mut o, 1050);
        // A second join of the same arming (other motor, any keepalive).
        assert_eq!(join(&mut d, G, 0b010, ka), Err(GroupError::AlreadyJoined));
        // The moving motor's keepalive is untouched: no alive -> expiry.
        advance(&mut d, &mut o, 2000);
        assert_eq!(d.fault().map(|f| f.code), Some(FaultCode::KeepaliveLost));
        assert!(!pos(&d, 0).moving);
    }
}

#[test]
fn join_before_alive_is_also_single() {
    let mut d = dev();
    join(&mut d, G, 0b001, 100).unwrap();
    assert_eq!(join(&mut d, G, 0b010, 100), Err(GroupError::AlreadyJoined));
}

#[test]
fn start_gate_cases() {
    let mut d = dev();
    join(&mut d, G, 0b001, 0).unwrap();
    let s = start_req(0, 1100);
    let r: EnqueueResult = reply(&mut d, StartStream::REQ_ID, StartStream::RESP_ID, &s);
    assert_eq!(r, Err(EnqueueError::GroupNotArmed));
    arm(&mut d, G, 0, 0, 0).unwrap();
    let r: EnqueueResult = reply(&mut d, StartStream::REQ_ID, StartStream::RESP_ID, &s);
    assert!(r.is_ok(), "{r:?}");
}

#[test]
fn undisarmed_arming_holds_its_id_and_motors_and_is_listed() {
    let mut d = dev();
    let mut o = Out::default();
    join(&mut d, G, 0b011, 100).unwrap();
    send(&mut d, &mut o, GroupAliveTopic::TOPIC_ID, &G);
    stream(&mut d, 0, 1000);
    advance(&mut d, &mut o, 1010);
    // The device stays strict: a moving member is busy; with an idle
    // member the next seq hits the held group id ...
    let g2 = GroupRef { group: 1, seq: 8 };
    assert_eq!(join(&mut d, g2, 0b001, 100), Err(GroupError::MotorBusy));
    assert_eq!(join(&mut d, g2, 0b010, 100), Err(GroupError::GroupBusy));
    let g3 = GroupRef { group: 2, seq: 1 };
    assert_eq!(
        join(&mut d, g3, 0b010, 100),
        Err(GroupError::MotorInOtherGroup)
    );
    // ... and tells the host what it holds, so the host can disarm it.
    let l: GroupList = reply(&mut d, GroupListEp::REQ_ID, GroupListEp::RESP_ID, &());
    assert_eq!(l.armings[0], Some(G));
    assert_eq!(&l.armings[1..], &[None, None, None]);
    assert_eq!(
        disarm(&mut d, G).stopped.map(|s| s.1),
        Some(StopCause::Disarm)
    );
    join(&mut d, g2, 0b011, 100).unwrap();
}

#[test]
fn second_arm_of_an_armed_trigger_is_refused() {
    let mut d = dev();
    join(&mut d, G, 0b001, 0).unwrap();
    arm(&mut d, G, 0, 0, 0).unwrap();
    assert_eq!(arm(&mut d, G, 1, 5, 0), Err(GroupError::AlreadyArmed));
}

#[test]
fn inputs_must_be_configured_before_read_or_arm() {
    let mut d = dev();
    let g = GroupRef { group: 0, seq: 1 };
    let arm = |input| TriggerArm {
        group: g,
        condition: TriggerCondition::Digital {
            input,
            level: true,
            min_ticks: 0,
        },
        alive_ticks: 0,
    };
    // Release input 1: reads mask it, arming refuses it.
    assert_eq!(
        d.configure_input(InputConfig {
            input: 1,
            pull: None,
            stop: None
        }),
        Ok(None)
    );
    assert_eq!(d.hal_mut().pulls[1], None);
    d.hal_mut().inputs = [true, true];
    let l: InputLevels = reply(&mut d, InputReadEp::REQ_ID, InputReadEp::RESP_ID, &());
    assert_eq!((l.count, l.levels, l.configured), (2, 0b01, 0b01));
    d.hal_mut().inputs = [false, false];
    assert_eq!(d.trigger_arm(arm(1)), Err(GroupError::InputNotConfigured));
    assert_eq!(
        d.configure_input(InputConfig {
            input: 2,
            pull: Some(InputPull::Down),
            stop: None
        }),
        Err(InputConfigError::NoSuchInput)
    );
    // Over the wire, and refused while armed as a trigger.
    let r: InputConfigResult = reply(
        &mut d,
        InputConfigEp::REQ_ID,
        InputConfigEp::RESP_ID,
        &InputConfig {
            input: 1,
            pull: Some(InputPull::Down),
            stop: None,
        },
    );
    assert_eq!(r, Ok(Some(InputPull::Down)));
    assert_eq!(d.hal_mut().pulls[1], Some(InputPull::Down));
    d.trigger_arm(arm(1)).unwrap();
    assert_eq!(
        d.configure_input(InputConfig {
            input: 1,
            pull: None,
            stop: None
        }),
        Err(InputConfigError::Armed)
    );
}

/// Topic sequence numbers stay one device-wide counter after the core
/// split (as on `main`): M's topics (`Triggered`, `GroupStopped`,
/// `TriggerAlive`) and L's (`Credit`, `Fault`, ...) interleave without
/// duplicates or gaps.
#[test]
fn topic_sequence_is_one_counter_across_cores() {
    let mut d = dev();
    let mut o = Out::default();
    join(&mut d, G, 0b011, 0).unwrap();
    arm(&mut d, G, 0, 0, 50).unwrap();
    for m in 0..3 {
        stream(&mut d, m, 1000);
    }
    advance(&mut d, &mut o, 1234);
    d.hal_mut().inputs[0] = true;
    advance(&mut d, &mut o, 2600);
    let m_keys = [
        TriggeredTopic::TOPIC_ID,
        GroupStoppedTopic::TOPIC_ID,
        TriggerAliveTopic::TOPIC_ID,
    ];
    let l_keys = [CreditTopic::TOPIC_ID, FaultTopic::TOPIC_ID];
    let (mut seqs, mut from_m, mut from_l) = (Vec::new(), 0, 0);
    for m in &o.0 {
        let (h, _) = split(m).unwrap();
        let is_m = m_keys.contains(&h.key);
        let is_l = l_keys.contains(&h.key);
        if is_m || is_l {
            from_m += usize::from(is_m);
            from_l += usize::from(is_l);
            let VarSeq::Seq1(n) = h.seq_no else {
                panic!("topic with a long sequence number");
            };
            seqs.push(n);
        }
    }
    assert!(
        from_m >= 2 && from_l >= 1,
        "both cores published: {from_m} {from_l}"
    );
    for w in seqs.windows(2) {
        assert_eq!(w[1], w[0].wrapping_add(1), "sequence {seqs:?}");
    }
}

// ------------------------------------------------------------ contexts
//
// Safety-table rows (`docs/dev/05-firmware-architecture.md`) with
// the cores run one at a time (`schedule.rs`): triggers and keepalive are
// M's alone, so their ticks do not depend on when H or L run.

/// One tick: M on time; H runs only when `h` (late or starved otherwise).
fn step_m(d: &mut Dev, o: &mut Out, h: bool) {
    d.hal_mut().now = d.hal().now.wrapping_add(1);
    let now = d.run_m(o);
    let c = d.next_chore();
    if h {
        d.run_h(c, now, o);
    }
    while d.run_l_work(o, 1) {}
}

fn l_send<T: Serialize>(d: &mut Dev, o: &mut Out, key: WireKey, body: &T) {
    let mut buf = [0u8; BUF];
    let n = encode(&mut buf, key, 1, body).unwrap();
    d.run_l_handle(&buf[..n], o);
}

/// Row "trigger stops its motors": a trigger while L refills the
/// triggered motor's queue (the refill lands between M's ticks, H never
/// runs) stops on the trigger tick with the same samples as the firmware
/// order; the refill never runs.
#[test]
fn ctx_trigger_while_l_refills_stops_on_the_trigger_tick() {
    let mut d = dev();
    let mut o = Out::default();
    join(&mut d, G, 0b011, 0).unwrap();
    arm(&mut d, G, 0, 0, 0).unwrap();
    for m in 0..3 {
        stream(&mut d, m, 1000);
    }
    while d.hal().now != 1234 {
        step_m(&mut d, &mut o, false);
    }
    d.hal_mut().inputs[0] = true;
    // The refill lands after the input went high, before M samples it.
    let w = kiseki_motion_eval::Segment::from_internal(1000, ONE, 0, 0);
    let refill = EnqueueSegment {
        motor: 0,
        seq: 1,
        segment: WireSegment {
            duration: 1000,
            d1: w.d1,
            d2: 0,
            d3: 0,
        },
    };
    l_send(&mut d, &mut o, Enqueue::REQ_ID, &refill);
    step_m(&mut d, &mut o, false);
    let t: Vec<Triggered> = o.take(TriggeredTopic::TOPIC_ID);
    assert_eq!(
        t,
        [Triggered {
            group: G,
            tick: 1235
        }]
    );
    while d.hal().now != 1400 {
        step_m(&mut d, &mut o, false);
    }
    let (p0, p1) = (pos(&d, 0), pos(&d, 1));
    assert_eq!((p0.stream_ticks, p1.stream_ticks), (24, 24));
    assert_eq!(p0.position, 24 * ONE as i128);
    assert!(!p0.moving && !p1.moving);
    assert!(pos(&d, 2).moving);
}

/// Row "keepalive expiry": checked per tick in M; with H never running
/// and every renewal taken in by M one tick after it arrived, the group
/// stops on the same tick as in the firmware order
/// (`keepalive_expiry_stops_group_and_faults`): L stamps the arrival tick
/// (before: the deadline ran from M's intake, one tick late).
#[test]
fn ctx_keepalive_expires_in_m_without_h() {
    let mut d = dev();
    let mut o = Out::default();
    join(&mut d, G, 0b001, 100).unwrap();
    d.hal_mut().now = 999;
    l_send(&mut d, &mut o, GroupAliveTopic::TOPIC_ID, &G);
    // M takes the alive in before L validates the stream start against
    // M's published group state (L's own forwarded command is not visible
    // to L until then: a step-3 race, bean ksk-gati).
    step_m(&mut d, &mut o, false);
    stream(&mut d, 0, 1000);
    for t in [1080, 1160, 1240] {
        while d.hal().now != t {
            step_m(&mut d, &mut o, false);
        }
        l_send(&mut d, &mut o, GroupAliveTopic::TOPIC_ID, &G);
    }
    while d.hal().now != 1340 {
        step_m(&mut d, &mut o, false);
    }
    assert!(pos(&d, 0).moving);
    step_m(&mut d, &mut o, false);
    assert!(!pos(&d, 0).moving);
    let s: Vec<GroupStopped> = o.take(GroupStoppedTopic::TOPIC_ID);
    assert_eq!(s[0].cause, StopCause::KeepaliveLost);
    assert_eq!(s[0].tick, 1341);
}

// ------------------------------------------------- late motion ticks (K-793)

/// One motion tick entered at `to` (late when `to` is more than a tick
/// after the last one).
fn tick_at(d: &mut Dev, o: &mut Out, to: Tick) {
    d.hal_mut().now = to;
    d.tick(o);
}

/// Samples at or before tick `t` of a stream started at `start` (the host's
/// mapping of a trigger tick onto the mirror, `kiseki-host` `read_back`).
fn samples_through(t: Tick, start: Tick) -> u32 {
    t.wrapping_sub(start) / MT + 1
}

/// On time, and late but caught up within the cap: the trigger keeps the
/// tick it was seen (no change from before K-793), no lag recorded.
#[test]
fn trigger_tick_unchanged_when_the_motion_ticks_keep_up() {
    let mut d = dev();
    let mut o = Out::default();
    join(&mut d, G, 0b001, 0).unwrap();
    arm(&mut d, G, 0, 0, 0).unwrap();
    stream(&mut d, 0, 1000);
    // Motion ticks every MT: on schedule.
    let mut t = 1000;
    while t != 1100 {
        t += MT;
        tick_at(&mut d, &mut o, t);
    }
    // Two ticks merged into one (20 late): the cap catches it up.
    tick_at(&mut d, &mut o, 1120);
    assert_eq!(d.catch_up_capped(), 0);
    d.hal_mut().inputs[0] = true;
    tick_at(&mut d, &mut o, 1127);
    let tr: Vec<Triggered> = o.take(TriggeredTopic::TOPIC_ID);
    assert_eq!(
        tr,
        [Triggered {
            group: G,
            tick: 1127
        }]
    );
    let a = disarm(&mut d, G);
    assert_eq!(a.triggered, Some(1127));
    assert_eq!(a.max_lag, 0);
    assert_eq!(pos(&d, 0).stream_ticks, samples_through(1127, 1000));
}

/// A motion tick far behind hits the catch-up cap: the trigger is stamped
/// with the tick of the last sample the motor stepped out, which the host
/// maps to exactly the samples the device ran, and the lag is reported.
#[test]
fn trigger_after_a_capped_catch_up_is_stamped_at_the_stepped_out_sample() {
    let mut d = dev();
    let mut o = Out::default();
    join(&mut d, G, 0b011, 0).unwrap();
    arm(&mut d, G, 0, 0, 0).unwrap();
    stream(&mut d, 0, 1000);
    stream(&mut d, 1, 1005);
    advance(&mut d, &mut o, 1100);
    // Last samples: motor 0 at 1100, motor 1 at 1095. Entered 100 late:
    // two samples each (1110, 1120 and 1105, 1115), still behind.
    d.hal_mut().inputs[0] = true;
    tick_at(&mut d, &mut o, 1200);
    assert!(d.catch_up_capped() > 0);
    let tr: Vec<Triggered> = o.take(TriggeredTopic::TOPIC_ID);
    // The earliest stepped-out sample of the members: motor 1's.
    assert_eq!(
        tr,
        [Triggered {
            group: G,
            tick: 1115
        }]
    );
    let s: Vec<GroupStopped> = o.take(GroupStoppedTopic::TOPIC_ID);
    assert_eq!(s[0].tick, 1200, "the stop is at the tick it happened");
    let (p0, p1) = (pos(&d, 0), pos(&d, 1));
    assert!(!p0.moving && !p1.moving);
    assert_eq!(p1.stream_ticks, samples_through(1115, 1005));
    assert_eq!(p1.position, i128::from(p1.stream_ticks) * ONE as i128);
    // Motor 0 ran one sample past the stamp (1120): within the sampling
    // quantisation of a motion tick, as for any trigger.
    assert_eq!(p0.stream_ticks, samples_through(1115, 1000) + 1);
    let a = disarm(&mut d, G);
    assert_eq!(a.triggered, Some(1115));
    assert_eq!(a.max_lag, 1200 - 1115);
}

/// The `min_ticks` filter still runs on the input's own time line: a
/// capped catch-up does not shorten it; the stamp is the stepped-out tick
/// of the run's first observation.
#[test]
fn min_ticks_filter_is_not_shortened_by_the_lag() {
    let mut d = dev();
    let mut o = Out::default();
    join(&mut d, G, 0b001, 0).unwrap();
    arm(&mut d, G, 0, 30, 0).unwrap();
    stream(&mut d, 0, 1000);
    advance(&mut d, &mut o, 1100);
    d.hal_mut().inputs[0] = true;
    tick_at(&mut d, &mut o, 1200);
    assert!(o.take::<Triggered>(TriggeredTopic::TOPIC_ID).is_empty());
    tick_at(&mut d, &mut o, 1229);
    assert!(o.take::<Triggered>(TriggeredTopic::TOPIC_ID).is_empty());
    tick_at(&mut d, &mut o, 1230);
    let tr: Vec<Triggered> = o.take(TriggeredTopic::TOPIC_ID);
    // First observation at 1200 with motor 0 stepped out to 1120.
    assert_eq!(
        tr,
        [Triggered {
            group: G,
            tick: 1120
        }]
    );
    assert!(disarm(&mut d, G).max_lag >= 80);
}

/// A trigger with no member motors on its device (the sensor device of a
/// group spanning devices) keeps the observation tick, even with a motor
/// of that device lagging outside the group.
#[test]
fn trigger_without_local_members_keeps_the_observation_tick() {
    let mut d = dev();
    let mut o = Out::default();
    arm(&mut d, G, 0, 0, 0).unwrap();
    stream(&mut d, 2, 1000);
    advance(&mut d, &mut o, 1100);
    d.hal_mut().inputs[0] = true;
    tick_at(&mut d, &mut o, 1200);
    assert!(d.catch_up_capped() > 0);
    let tr: Vec<Triggered> = o.take(TriggeredTopic::TOPIC_ID);
    assert_eq!(
        tr,
        [Triggered {
            group: G,
            tick: 1200
        }]
    );
    assert_eq!(disarm(&mut d, G).max_lag, 0);
}

/// Timed output (a lead): a catch-up behind by less than the lead leaves
/// the steps placed ahead of the clock, played on time: no lag, the stamp
/// is the observation tick. Behind by more than the lead: the stamp is the
/// last placed sample.
#[test]
fn timed_output_lag_counts_only_past_the_lead() {
    for (late_to, want_tick, want_lag) in [(1140, 1140, 0), (1200, 1150, 50)] {
        let mut d = dev();
        let mut o = Out::default();
        d.hal_mut().lead = 3 * MT;
        join(&mut d, G, 0b001, 0).unwrap();
        arm(&mut d, G, 0, 0, 0).unwrap();
        stream(&mut d, 0, 1000);
        advance(&mut d, &mut o, 1100);
        // Evaluated through 1130 (now + lead).
        assert_eq!(pos(&d, 0).stream_ticks, 14);
        d.hal_mut().inputs[0] = true;
        tick_at(&mut d, &mut o, late_to);
        assert!(d.catch_up_capped() > 0, "{late_to}");
        let tr: Vec<Triggered> = o.take(TriggeredTopic::TOPIC_ID);
        assert_eq!(
            tr,
            [Triggered {
                group: G,
                tick: want_tick
            }],
            "{late_to}"
        );
        assert_eq!(disarm(&mut d, G).max_lag, want_lag, "{late_to}");
    }
}

/// K-793 review finding 2: on hardware `now` is read after the intake, so
/// it is later than the tick's scheduled time. The stamp uses the lag at
/// `now` (the input is read then); the reported lag is taken at the
/// scheduled time, as in the simulator where the two are equal, so a tick
/// that missed exactly three periods reports two motion ticks (at the
/// host's bound, not past it) on both.
#[test]
fn reported_lag_is_taken_at_the_scheduled_tick_time() {
    let mut d = dev();
    let mut o = Out::default();
    join(&mut d, G, 0b001, 0).unwrap();
    arm(&mut d, G, 0, 0, 0).unwrap();
    stream(&mut d, 0, 1000);
    advance(&mut d, &mut o, 1100);
    // Scheduled at 1140 (1110, 1120, 1130 missed), entered 5 ticks later:
    // the cap runs 1110 and 1120.
    d.hal_mut().inputs[0] = true;
    d.hal_mut().tick_at = Some(1140);
    tick_at(&mut d, &mut o, 1145);
    assert!(d.catch_up_capped() > 0);
    let tr: Vec<Triggered> = o.take(TriggeredTopic::TOPIC_ID);
    assert_eq!(
        tr,
        [Triggered {
            group: G,
            tick: 1120
        }]
    );
    let a = disarm(&mut d, G);
    assert_eq!(a.triggered, Some(1120));
    assert_eq!(a.max_lag, 2 * MT);
}

/// The lag is recorded over the whole arming, also when it is over before
/// the trigger (the device caught up again), and reported in the disarm.
#[test]
fn lag_while_armed_is_reported_in_the_disarm() {
    let mut d = dev();
    let mut o = Out::default();
    join(&mut d, G, 0b001, 0).unwrap();
    arm(&mut d, G, 1, 0, 0).unwrap();
    stream(&mut d, 0, 1000);
    advance(&mut d, &mut o, 1100);
    tick_at(&mut d, &mut o, 1160);
    advance(&mut d, &mut o, 1300);
    let a = disarm(&mut d, G);
    assert_eq!(a.max_lag, 1160 - 1120);
    assert!(a.triggered.is_none());
}

/// Runs `n` motion ticks and takes the faults published.
fn ticks(d: &mut Dev, n: u32) -> Vec<Fault> {
    let mut out = Out::default();
    for _ in 0..n {
        d.hal_mut().now = d.hal_mut().now.wrapping_add(MT);
        d.tick(&mut out);
    }
    out.take(FaultTopic::TOPIC_ID)
}

/// Input `input` as a stop button pressed when high.
fn stop_button(d: &mut Dev, input: u8) {
    let r = d.configure_input(InputConfig {
        input,
        pull: Some(InputPull::Up),
        stop: Some(true),
    });
    assert_eq!(r, Ok(Some(InputPull::Up)));
}

fn clear(d: &mut Dev) -> ClearFaultAck {
    reply(d, ClearFaultEp::REQ_ID, ClearFaultEp::RESP_ID, &ClearFault)
}

#[test]
fn a_stop_button_latches_a_fault_after_its_filter_time() {
    let mut d = dev();
    // Pressed high; input 0 is not watched.
    stop_button(&mut d, 1);
    d.hal_mut().inputs = [true, false];
    assert_eq!(ticks(&mut d, 100), []);
    // A bounce shorter than the filter (20 ms, 20 motion ticks: 2 looks).
    d.hal_mut().inputs[1] = true;
    assert_eq!(ticks(&mut d, 8), []);
    d.hal_mut().inputs[1] = false;
    assert_eq!(ticks(&mut d, 16), []);
    // A halt does not end the watch.
    let _: HaltAck = reply(&mut d, HaltEp::REQ_ID, HaltEp::RESP_ID, &Halt);
    d.hal_mut().inputs[1] = true;
    let f = ticks(&mut d, 40);
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(
        (f[0].code, f[0].severity, f[0].detail),
        (FaultCode::StopInput, Severity::StopMotion, 0b10)
    );
    assert_eq!(d.fault().map(|f| f.code), Some(FaultCode::StopInput));
    // Once per press, however long it is held (past the tick's wrap).
    d.hal_mut().now = d.hal_mut().now.wrapping_add(1 << 31);
    assert_eq!(ticks(&mut d, 100), []);
    // Released and pressed again, not cleared between: a new press.
    d.hal_mut().inputs[1] = false;
    assert_eq!(ticks(&mut d, 40), []);
    d.hal_mut().inputs[1] = true;
    assert_eq!(ticks(&mut d, 40).len(), 1);
    // Cleared while held: raised again at the next look.
    let a = clear(&mut d);
    assert_eq!(a.cleared.map(|f| f.code), Some(FaultCode::StopInput));
    assert_eq!(a.watched, 0b10);
    assert_eq!(ticks(&mut d, 8).len(), 1);
    // Released and cleared: quiet, and still watched.
    d.hal_mut().inputs[1] = false;
    ticks(&mut d, 8);
    assert!(clear(&mut d).cleared.is_some());
    assert_eq!(ticks(&mut d, 100), []);
    assert_eq!(d.fault(), None);
    d.hal_mut().inputs[1] = true;
    assert_eq!(ticks(&mut d, 40).len(), 1);
}

#[test]
fn a_stop_button_is_reported_behind_another_fault() {
    let mut d = dev();
    stop_button(&mut d, 1);
    let other = Fault {
        source: FaultSource::System,
        code: FaultCode::Late,
        severity: Severity::StopMotion,
        tick: 0,
        detail: 0,
    };
    d.raise_fault(other);
    ticks(&mut d, 1);
    d.hal_mut().inputs[1] = true;
    let f = ticks(&mut d, 40);
    assert!(f.iter().any(|f| f.code == FaultCode::StopInput), "{f:?}");
    assert_eq!(d.fault().map(|f| f.code), Some(FaultCode::Late));
}

/// A host that comes back takes `HostLost` for harmless: a press after it
/// must be what it is told.
#[test]
fn a_stop_button_replaces_a_latched_host_lost() {
    let mut d = dev();
    stop_button(&mut d, 1);
    d.raise_fault(Fault {
        source: FaultSource::System,
        code: FaultCode::HostLost,
        severity: Severity::Shutdown,
        tick: 0,
        detail: 5000,
    });
    ticks(&mut d, 1);
    d.hal_mut().inputs[1] = true;
    ticks(&mut d, 40);
    assert_eq!(
        clear(&mut d).cleared.map(|f| f.code),
        Some(FaultCode::StopInput)
    );
}

/// The device stops its own motion: nothing from the host after the start.
#[test]
fn a_stop_button_stops_the_motors() {
    let mut d = dev();
    stop_button(&mut d, 1);
    let now = d.hal_mut().now;
    stream(&mut d, 0, now + 20);
    ticks(&mut d, 8);
    let before = d.hal_mut().steps[0];
    ticks(&mut d, 8);
    assert_ne!(d.hal_mut().steps[0], before, "not moving");
    d.hal_mut().inputs[1] = true;
    let f = ticks(&mut d, 24);
    assert_eq!(f.len(), 1, "{f:?}");
    let stopped = d.hal_mut().steps[0];
    ticks(&mut d, 20);
    assert_eq!(d.hal_mut().steps[0], stopped);
}

/// An outbox whose datagrams have `1` bytes of room.
struct Short(Out, usize);
impl Outbox for Short {
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull> {
        let n = self.1;
        self.0.grant().map(|b| &mut b[..n])
    }
    fn commit(&mut self, len: usize) {
        self.0.commit(len);
    }
}

/// The replies sent as `WireWords`: postcard's bytes of the message, and
/// in a datagram too short for them no reply, counted.
#[test]
fn word_replies_are_postcards_bytes_or_dropped() {
    let mut d = dev();
    stop_button(&mut d, 1);
    d.hal_mut().inputs = [true, false];
    let levels = InputLevels {
        count: 2,
        levels: 0b01,
        configured: 0b11,
        watched: 0b10,
    };
    let stats = LinkStats {
        rx_bad: d.counters().bad_messages,
        ..d.hal_mut().link_counters()
    };
    let mut buf = [0u8; BUF];
    let n = encode(&mut buf, InputReadEp::RESP_ID, 1, &levels).unwrap();
    let levels = buf[..n].to_vec();
    let n = encode(&mut buf, LinkStatsEp::RESP_ID, 1, &stats).unwrap();
    let stats = buf[..n].to_vec();
    for (key, want) in [(InputReadEp::REQ_ID, levels), (LinkStatsEp::REQ_ID, stats)] {
        let n = encode(&mut buf, key, 1, &()).unwrap();
        for room in 0..want.len() {
            let dropped = d.counters().tx_dropped;
            let mut o = Short(Out::default(), room);
            d.handle(&buf[..n], &mut o);
            assert!(o.0.0.is_empty(), "{room} bytes");
            assert_eq!(d.counters().tx_dropped, dropped + 1, "{room} bytes");
        }
        let mut o = Short(Out::default(), want.len());
        d.handle(&buf[..n], &mut o);
        assert_eq!(o.0.0, [want]);
    }
}

#[test]
fn a_stop_button_is_watched_until_configured_otherwise() {
    let mut d = dev();
    let watched = |d: &mut Dev| {
        let l: InputLevels = reply(d, InputReadEp::REQ_ID, InputReadEp::RESP_ID, &());
        (l.configured, l.watched)
    };
    stop_button(&mut d, 1);
    assert_eq!(watched(&mut d), (0b11, 0b10));
    // Another input's configuration leaves it alone.
    let release = |input| InputConfig {
        input,
        pull: None,
        stop: Some(true),
    };
    assert_eq!(d.configure_input(release(0)), Ok(None));
    assert_eq!(watched(&mut d), (0b10, 0b10));
    // Released: not watched, whatever the request says of a button.
    assert_eq!(d.configure_input(release(1)), Ok(None));
    assert_eq!(watched(&mut d), (0, 0));
    d.hal_mut().inputs = [true, true];
    assert_eq!(ticks(&mut d, 100), []);
}
