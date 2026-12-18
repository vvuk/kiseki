// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Motor groups in fw-core (`docs/proposals/motor-groups-proposal.md` sections 4,
//! 5 and 8; slice 2): join and split, refusals, phase alignment, derived
//! positions, the member busy rule, the grouping's limit. The board is a
//! mock whose step output plays a joined leader's samples on every member
//! (mirrored for an inverted one), as the group merger does; the
//! simulator's tests (`kiseki-sim`) run the real merger.
extern crate std;
use super::*;
use kiseki_motion_eval::{ONE, whole_steps};
use std::vec::Vec;

pub(crate) const BUF: usize = 255;
pub(crate) const MT: u32 = 10;
/// Motor 0 ungrouped (X), group 0: motors 1 (leader), 2 and 3.
pub(crate) const GROUP: u8 = 0b1110;
pub(crate) const LIMIT_SPLIT: u8 = 4;
pub(crate) const LIMIT_JOINED: u8 = 9;

#[derive(Debug, Default)]
pub(crate) struct Mock {
    pub(crate) now: Tick,
    /// Steps played per motor (the pins).
    pub(crate) played: [i64; 4],
    /// The step output's grouping, as switched by fw-core.
    pub(crate) joined: bool,
    pub(crate) invert: u8,
    /// Calls of `motor_group_switch` that changed something.
    pub(crate) switches: u32,
    /// The step output refuses the next switch with this.
    pub(crate) refuse: Option<MotorGroupError>,
    /// `MOTOR_GROUPS` off (a plain image).
    pub(crate) plain: bool,
    /// Driver enable line per motor (what `set_enabled` last wrote).
    pub(crate) en: [bool; 4],
    /// Samples a motor's STEP output played while its driver was off.
    pub(crate) stepped_released: [u32; 4],
    /// Motors with a TMC2209 on a register bus (0: none, the default).
    pub(crate) bus: u8,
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
    fn input_count(&self) -> u8 {
        1
    }
    fn configure_input(&mut self, _i: u8, _pull: Option<InputPull>) -> bool {
        true
    }
}
impl StepOutput for Mock {
    const MOTOR_GROUPS: bool = true;
    fn step(&mut self, motor: u8, steps: i32) {
        let m = usize::from(motor);
        assert!(
            !(self.joined && (m == 2 || m == 3)),
            "a joined follower got its own sample"
        );
        self.played[m] += i64::from(steps);
        if !self.en[m] {
            self.stepped_released[m] += 1;
        }
        if self.joined && m == 1 {
            for j in 2..4 {
                let s = if self.invert & (1 << j) != 0 {
                    -steps
                } else {
                    steps
                };
                self.played[j] += i64::from(s);
                if !self.en[j] {
                    self.stepped_released[j] += 1;
                }
            }
        }
    }
    fn set_enabled(&mut self, motor: u8, on: bool) {
        self.en[usize::from(motor)] = on;
    }
    fn driver(&self, motor: u8) -> Option<DriverInfo> {
        (motor < 8 && self.bus & (1 << motor) != 0).then_some(DriverInfo {
            kind: DriverKind::Tmc2209,
            address: motor,
            configured: false,
        })
    }
    fn motor_groups(&self) -> [u8; MAX_MOTOR_GROUPS] {
        if self.plain { [0; 4] } else { [GROUP, 0, 0, 0] }
    }
    fn motor_group_switch(&mut self, group: u8, join: Option<u8>) -> Result<(), MotorGroupError> {
        assert_eq!(group, 0);
        if let Some(e) = self.refuse.take() {
            return Err(e);
        }
        self.joined = join.is_some();
        self.invert = join.unwrap_or(0);
        self.switches += 1;
        Ok(())
    }
    fn grouping_limit(&self, joined: u8) -> Option<u8> {
        Some(if joined & 1 != 0 {
            LIMIT_JOINED
        } else {
            LIMIT_SPLIT
        })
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

/// The plain image's board: no motor groups.
#[derive(Debug, Default)]
struct Plain(Mock);
impl Clock for Plain {
    fn now(&self) -> Tick {
        self.0.now
    }
}
impl Pins for Plain {
    fn pin_count(&self) -> u8 {
        0
    }
    fn toggle(&mut self, _pin: u8) {}
}
impl StepOutput for Plain {
    fn step(&mut self, motor: u8, steps: i32) {
        self.0.played[usize::from(motor)] += i64::from(steps);
    }
}
impl DeviceIdentity for Plain {}
impl crate::EddyProbes for Plain {}
impl crate::LoadCells for Plain {}
impl crate::Leds for Plain {}
impl crate::Accelerometers for Plain {}
impl Thermal for Plain {}
impl Sensors for Plain {
    fn sensor_count(&self) -> u8 {
        0
    }
    fn read(&mut self, _s: u8) -> u16 {
        0
    }
}

pub(crate) struct Out(Vec<Vec<u8>>, [u8; BUF]);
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

pub(crate) type Dev = Device<Mock, 4, 4, 0>;

pub(crate) fn cfg() -> Config {
    Config {
        board_hash: 0,
        link: LinkKind::Virtual,
        tick_rate_hz: 10_000,
        motion_tick_ticks: MT,
        max_segment_order: 3,
        max_message: BUF as u16,
        max_steps_per_tick: LIMIT_SPLIT,
        bootloader: BootloaderKind::Simulated,
        reset_cause: ResetCause::default(),
        watchdog: false,
        bench: false,
    }
}

pub(crate) fn dev() -> Dev {
    let mut d = Device::new(Mock::default(), cfg());
    d.hal_mut().now = 1000;
    for motor in 0..4 {
        d.motor_enable(MotorEnable {
            motor,
            enable: true,
        })
        .unwrap();
    }
    d.configure_input(InputConfig {
        input: 0,
        pull: Some(InputPull::Up),
    })
    .unwrap();
    d
}

pub(crate) fn reply<T: for<'a> serde::Deserialize<'a>, H: Hal, const M: usize>(
    d: &mut Device<H, M, 4, 0>,
    key: WireKey,
    resp: WireKey,
    body: &impl Serialize,
) -> T {
    let mut buf = [0u8; BUF];
    let n = encode(&mut buf, key, 1, body).unwrap();
    let mut o = Out::default();
    d.handle(&buf[..n], &mut o);
    let mut v: Vec<T> = o.take(resp);
    assert_eq!(v.len(), 1);
    v.remove(0)
}

pub(crate) fn set(d: &mut Dev, joined: bool, invert: u8) -> MotorGroupResult {
    set_group(d, 0, joined, invert)
}

pub(crate) fn set_group(d: &mut Dev, group: u8, joined: bool, invert: u8) -> MotorGroupResult {
    let r = MotorGroupSet {
        group,
        joined,
        invert,
    };
    reply(d, MotorGroupSetEp::REQ_ID, MotorGroupSetEp::RESP_ID, &r)
}

pub(crate) fn get<H: Hal>(d: &mut Device<H, 4, 4, 0>) -> MotorGroupState {
    reply(d, MotorGroupGetEp::REQ_ID, MotorGroupGetEp::RESP_ID, &())
}

pub(crate) fn pos(d: &Dev, motor: u8) -> PositionReport {
    d.position(motor).unwrap()
}

/// A move of `n` samples at `d1` (Q.55 per sample) starting at `start`,
/// ended by a one-sample segment at rest: two requests.
pub(crate) fn mv(d: &mut Dev, motor: u8, start: Tick, n: u32, d1: i64) -> [EnqueueResult; 2] {
    let w = kiseki_motion_eval::Segment::from_internal(n, d1, 0, 0);
    let s = StreamStart {
        motor,
        seq: 0,
        start,
        end: false,
        segment: WireSegment {
            duration: n,
            d1: w.d1,
            d2: 0,
            d3: 0,
        },
    };
    let a = reply(d, StartStream::REQ_ID, StartStream::RESP_ID, &s);
    let e = EnqueueSegment {
        motor,
        seq: 1,
        segment: WireSegment {
            duration: 1,
            d1: 0,
            d2: 0,
            d3: 0,
        },
    };
    let b = reply(d, EnqueueEnd::REQ_ID, EnqueueEnd::RESP_ID, &e);
    [a, b]
}

pub(crate) fn ok_mv(d: &mut Dev, motor: u8, n: u32, d1: i64) {
    let at = d.hal().now.wrapping_add(MT);
    let [a, b] = mv(d, motor, at, n, d1);
    a.unwrap();
    b.unwrap();
}

/// The mirror relation on the pins: every motor's played steps equal the
/// whole microsteps of the position the device reports (every motor
/// started at 0).
pub(crate) fn check_mirror(d: &Dev) {
    for m in 0..4 {
        assert_eq!(
            d.hal().played[usize::from(m)],
            whole_steps(pos(d, m).position),
            "motor {m}: played {:?}",
            d.hal().played
        );
    }
}

/// Run motion ticks until `to`, checking the mirror at every tick.
pub(crate) fn run(d: &mut Dev, to: Tick) {
    let mut o = Out::default();
    let mut n = 0u32;
    while d.hal().now != to {
        d.hal_mut().now = d.hal().now.wrapping_add(1);
        d.tick(&mut o);
        check_mirror(d);
        n += 1;
        assert!(n < 1_000_000);
    }
}

/// Run `n` device ticks (see [`run`]).
pub(crate) fn run_for(d: &mut Dev, n: u32) {
    let to = d.hal().now.wrapping_add(n);
    run(d, to);
}

/// Run until every motor is idle (bounded).
pub(crate) fn settle(d: &mut Dev) {
    let mut o = Out::default();
    for _ in 0..100_000 {
        if (0..4).all(|m| !pos(d, m).moving) {
            // One more tick for the segment end's bookkeeping.
            d.hal_mut().now = d.hal().now.wrapping_add(MT);
            d.tick(&mut o);
            return;
        }
        d.hal_mut().now = d.hal().now.wrapping_add(1);
        d.tick(&mut o);
        check_mirror(d);
    }
    panic!("never idle");
}

/// Put the motors at whole-and-fractional positions: 1 at +10.5, 2 at
/// +3.25, 3 at -7.75 (and 0 at +2).
pub(crate) fn spread(d: &mut Dev) {
    ok_mv(d, 0, 4, ONE / 2);
    ok_mv(d, 1, 21, ONE / 2);
    ok_mv(d, 2, 13, ONE / 4);
    ok_mv(d, 3, 31, -ONE / 4);
    settle(d);
    assert_eq!(pos(d, 1).position, 21 * i128::from(ONE) / 2);
    assert_eq!(pos(d, 2).position, 13 * i128::from(ONE) / 4);
    assert_eq!(pos(d, 3).position, -31 * i128::from(ONE) / 4);
}

#[test]
fn motor_group_get_reports_groups_and_limits() {
    let mut d = dev();
    let s = get(&mut d);
    assert_eq!(
        s,
        MotorGroupState {
            groups: [GROUP, 0, 0, 0],
            joined: 0,
            invert: 0,
            limit: LIMIT_SPLIT,
            limit_joined: LIMIT_JOINED,
        }
    );
    // Capabilities keep the boot grouping's limit.
    assert_eq!(d.capabilities().max_steps_per_tick, LIMIT_SPLIT);
}

#[test]
fn plain_image_has_no_groups() {
    let mut d: Device<Plain, 4, 4, 0> = Device::new(Plain::default(), cfg());
    let s = get(&mut d);
    assert_eq!(
        s,
        MotorGroupState {
            groups: [0; 4],
            joined: 0,
            invert: 0,
            limit: LIMIT_SPLIT,
            limit_joined: LIMIT_SPLIT,
        }
    );
    let r: MotorGroupResult = reply(
        &mut d,
        MotorGroupSetEp::REQ_ID,
        MotorGroupSetEp::RESP_ID,
        &MotorGroupSet {
            group: 0,
            joined: true,
            invert: 0,
        },
    );
    assert_eq!(r, Err(MotorGroupError::NoSuchGroup));
    // A body that does not decode is refused the same way (not decoded).
    let mut buf = [0u8; BUF];
    let n = encode(&mut buf, MotorGroupSetEp::REQ_ID, 1, &0u8).unwrap();
    let mut o = Out::default();
    d.handle(&buf[..n], &mut o);
    let r: Vec<MotorGroupResult> = o.take(MotorGroupSetEp::RESP_ID);
    assert_eq!(r, [Err(MotorGroupError::NoSuchGroup)]);
    assert!(o.0.is_empty(), "nothing else answered");
    // The motor requests answer as before (M not disturbed).
    d.motor_enable(MotorEnable {
        motor: 1,
        enable: true,
    })
    .unwrap();
    assert!(d.position(1).is_ok());
}

/// The fixed answers of an image without motor groups are the encoder's
/// bytes of the typed values.
#[test]
fn plain_answers_are_the_encoders_bytes() {
    let body = |key: WireKey, v: &dyn Fn(&mut [u8]) -> usize| -> Vec<u8> {
        let mut buf = [0u8; BUF];
        let n = v(&mut buf);
        let (h, b) = split(&buf[..n]).unwrap();
        assert_eq!(h.key, key);
        b.to_vec()
    };
    let err: MotorGroupResult = Err(MotorGroupError::NoSuchGroup);
    let set = body(MotorGroupSetEp::RESP_ID, &|b| {
        encode(b, MotorGroupSetEp::RESP_ID, 1, &err).unwrap()
    });
    assert_eq!(set, crate::link::PLAIN_MOTOR_GROUP_SET);
    for limit in [0, 1, LIMIT_SPLIT, u8::MAX] {
        let st = MotorGroupState {
            groups: [0; MAX_MOTOR_GROUPS],
            joined: 0,
            invert: 0,
            limit,
            limit_joined: limit,
        };
        let get = body(MotorGroupGetEp::RESP_ID, &|b| {
            encode(b, MotorGroupGetEp::RESP_ID, 1, &st).unwrap()
        });
        assert_eq!(get, crate::link::plain_motor_group_state(limit));
    }
}

#[test]
fn group_reply_carries_grouping_limit() {
    let mut d = dev();
    let j = set(&mut d, true, 0).unwrap();
    assert_eq!(
        (j.joined, j.limit, j.limit_joined),
        (1, LIMIT_JOINED, LIMIT_JOINED)
    );
    assert_eq!(get(&mut d), j);
    let s = set(&mut d, false, 0).unwrap();
    assert_eq!(
        (s.joined, s.limit, s.limit_joined),
        (0, LIMIT_SPLIT, LIMIT_JOINED)
    );
    assert_eq!(get(&mut d), s);
}

#[test]
fn motor_group_set_idempotent() {
    let mut d = dev();
    spread(&mut d);
    let j = set(&mut d, true, 0b1000).unwrap();
    assert_eq!((j.joined, j.invert), (1, 0b1000));
    assert_eq!(d.hal().switches, 1);
    let before: Vec<_> = (0..4).map(|m| pos(&d, m).position).collect();
    // The group moves, then a repeated join: K is kept (not recomputed
    // from the new positions), nothing switches.
    ok_mv(&mut d, 1, 7, ONE / 2);
    settle(&mut d);
    let moved: Vec<_> = (0..4).map(|m| pos(&d, m).position).collect();
    assert_ne!(before, moved);
    assert_eq!(set(&mut d, true, 0b1000), Ok(j));
    assert_eq!(d.hal().switches, 1);
    let again: Vec<_> = (0..4).map(|m| pos(&d, m).position).collect();
    assert_eq!(moved, again);
    // Another mask: Mismatch, nothing changes.
    assert_eq!(set(&mut d, true, 0b0100), Err(MotorGroupError::Mismatch));
    assert_eq!(set(&mut d, true, 0), Err(MotorGroupError::Mismatch));
    assert_eq!(get(&mut d), j);
    // Split, and split again: a no-op.
    let s = set(&mut d, false, 0).unwrap();
    assert_eq!(d.hal().switches, 2);
    assert_eq!(set(&mut d, false, 0), Ok(s));
    assert_eq!(d.hal().switches, 2);
    let split: Vec<_> = (0..4).map(|m| pos(&d, m).position).collect();
    assert_eq!(split, again, "a split moves no motor");
    check_mirror(&d);
}

#[test]
fn motor_group_set_refusals() {
    let mut d = dev();
    let boot = get(&mut d);
    let unchanged = |d: &mut Dev| {
        assert_eq!(get(d), boot);
        assert_eq!(d.hal().switches, 0);
        assert!(!d.hal().joined);
    };
    // Unknown group: an empty slot and an index past the table.
    assert_eq!(
        set_group(&mut d, 1, true, 0),
        Err(MotorGroupError::NoSuchGroup)
    );
    assert_eq!(
        set_group(&mut d, 9, false, 0),
        Err(MotorGroupError::NoSuchGroup)
    );
    // Inversion masks: the leader, a motor outside the group.
    assert_eq!(set(&mut d, true, 0b0010), Err(MotorGroupError::BadInvert));
    assert_eq!(set(&mut d, true, 0b0001), Err(MotorGroupError::BadInvert));
    unchanged(&mut d);
    // The step output refuses (members on one DIR pin, one inverted).
    d.hal_mut().refuse = Some(MotorGroupError::BadInvert);
    assert_eq!(set(&mut d, true, 0b0100), Err(MotorGroupError::BadInvert));
    unchanged(&mut d);
    // Busy: any motor of the device moving (here the ungrouped one).
    ok_mv(&mut d, 0, 50, ONE / 2);
    assert_eq!(set(&mut d, true, 0), Err(MotorGroupError::Busy));
    run_for(&mut d, 100);
    assert_eq!(set(&mut d, true, 0), Err(MotorGroupError::Busy));
    settle(&mut d);
    // Busy: a segment queued for a later start.
    let at = d.hal().now.wrapping_add(10_000);
    let [a, _] = mv(&mut d, 2, at, 4, ONE);
    a.unwrap();
    assert_eq!(set(&mut d, true, 0), Err(MotorGroupError::Busy));
    run(&mut d, at.wrapping_add(200));
    settle(&mut d);
    unchanged(&mut d);
    // Busy: a member in a stop group (armed or not).
    let g = GroupRef { group: 1, seq: 1 };
    d.group_join(GroupJoin {
        group: g,
        motors: 0b0100,
        keepalive_ticks: 0,
    })
    .unwrap();
    assert_eq!(set(&mut d, true, 0), Err(MotorGroupError::Busy));
    let ack: DisarmAck = reply(&mut d, GroupDisarmEp::REQ_ID, GroupDisarmEp::RESP_ID, &g);
    assert_eq!(ack.stopped, None);
    unchanged(&mut d);
    // The leader in a stop group may join; it may not split.
    d.group_join(GroupJoin {
        group: g,
        motors: 0b0010,
        keepalive_ticks: 0,
    })
    .unwrap();
    assert!(set(&mut d, true, 0).is_ok());
    assert_eq!(set(&mut d, false, 0), Err(MotorGroupError::Busy));
    let _: DisarmAck = reply(&mut d, GroupDisarmEp::REQ_ID, GroupDisarmEp::RESP_ID, &g);
    // A stop group naming a joined follower: refused.
    assert_eq!(
        d.group_join(GroupJoin {
            group: g,
            motors: 0b0101,
            keepalive_ticks: 0,
        }),
        Err(GroupError::Grouped)
    );
    // Faulted: a latched fault refuses both ways; the grouping stays.
    d.raise_fault(Fault {
        source: FaultSource::System,
        code: FaultCode::InternalError,
        severity: Severity::StopMotion,
        tick: 0,
        detail: 0,
    });
    assert_eq!(set(&mut d, false, 0), Err(MotorGroupError::Faulted));
    assert_eq!(set(&mut d, true, 0), Err(MotorGroupError::Faulted));
    assert_eq!(get(&mut d).joined, 1);
    d.clear_fault();
    assert_eq!(set(&mut d, false, 0).map(|s| s.joined), Ok(0));
}

#[test]
fn joined_follower_streams_refused_and_members_must_be_enabled() {
    let mut d = dev();
    set(&mut d, true, 0).unwrap();
    let at = d.hal().now.wrapping_add(MT);
    for m in [2, 3] {
        let [a, b] = mv(&mut d, m, at, 4, ONE);
        assert_eq!(a, Err(EnqueueError::Grouped));
        assert_eq!(b, Err(EnqueueError::Grouped));
    }
    // A member released: the leader's stream is refused.
    d.motor_enable(MotorEnable {
        motor: 3,
        enable: false,
    })
    .unwrap();
    let [a, _] = mv(&mut d, 1, at, 4, ONE);
    assert_eq!(a, Err(EnqueueError::MotorDisabled));
    d.motor_enable(MotorEnable {
        motor: 3,
        enable: true,
    })
    .unwrap();
    ok_mv(&mut d, 1, 4, ONE);
    settle(&mut d);
    assert_eq!(d.hal().played, [0, 4, 4, 4]);
    // Split: each member takes its own stream again, from its position.
    set(&mut d, false, 0).unwrap();
    ok_mv(&mut d, 3, 4, -ONE);
    settle(&mut d);
    assert_eq!(d.hal().played, [0, 4, 4, 0]);
}

#[test]
fn joined_member_disable_refused_while_group_moves() {
    let mut d = dev();
    set(&mut d, true, 0).unwrap();
    ok_mv(&mut d, 1, 100, ONE / 2);
    run_for(&mut d, 200);
    assert!(pos(&d, 2).moving, "a follower reports its leader's stream");
    for m in [1, 2, 3] {
        assert_eq!(
            d.motor_enable(MotorEnable {
                motor: m,
                enable: false
            }),
            Err(EnableError::Busy),
            "motor {m}"
        );
    }
    // The ungrouped motor is idle: its release is accepted.
    assert!(
        d.motor_enable(MotorEnable {
            motor: 0,
            enable: false
        })
        .is_ok()
    );
    settle(&mut d);
    assert!(
        d.motor_enable(MotorEnable {
            motor: 2,
            enable: false
        })
        .is_ok()
    );
    check_mirror(&d);
}

#[test]
fn join_aligns_phase_without_step() {
    let mut d = dev();
    spread(&mut d);
    let played = d.hal().played;
    let before: Vec<_> = (0..4).map(|m| pos(&d, m).position).collect();
    set(&mut d, true, 0b1000).unwrap();
    run_for(&mut d, 100);
    assert_eq!(d.hal().played, played, "no step at the join");
    let half = i128::from(ONE) / 2;
    let p: Vec<_> = (0..4).map(|m| pos(&d, m).position).collect();
    for m in 0..4 {
        assert_eq!(whole_steps(p[m]), whole_steps(before[m]), "motor {m}");
    }
    // The plain member takes the leader's fraction (10.5 -> 3.5), the
    // inverted one is mid-step (-7.75 -> -7.5).
    assert_eq!(p[1], before[1]);
    assert_eq!(p[2], 3 * i128::from(ONE) + half);
    assert_eq!(p[3], -8 * i128::from(ONE) + half);
    // Split: the same positions, no step.
    set(&mut d, false, 0).unwrap();
    let q: Vec<_> = (0..4).map(|m| pos(&d, m).position).collect();
    assert_eq!(p, q);
    assert_eq!(d.hal().played, played);
}

#[test]
fn derived_positions_across_integers() {
    let mut d = dev();
    spread(&mut d);
    set(&mut d, true, 0b1000).unwrap();
    let (l0, m2, m3) = (
        whole_steps(pos(&d, 1).position),
        whole_steps(pos(&d, 2).position),
        whole_steps(pos(&d, 3).position),
    );
    // Forward 5.5, back 9.25, forward 0.25: the leader crosses integers
    // both ways; the mirror holds at every tick (`run`).
    ok_mv(&mut d, 1, 11, ONE / 2);
    settle(&mut d);
    ok_mv(&mut d, 1, 37, -ONE / 4);
    settle(&mut d);
    ok_mv(&mut d, 1, 1, ONE / 4);
    settle(&mut d);
    let l = whole_steps(pos(&d, 1).position);
    let moved = l - l0;
    assert_eq!(whole_steps(pos(&d, 2).position), m2 + moved);
    assert_eq!(whole_steps(pos(&d, 3).position), m3 - moved);
    // Split, an independent move of each member, join again (new K),
    // split again: the relation holds throughout.
    set(&mut d, false, 0).unwrap();
    ok_mv(&mut d, 2, 9, ONE / 3);
    ok_mv(&mut d, 3, 5, -ONE / 2);
    settle(&mut d);
    set(&mut d, true, 0b0100).unwrap();
    ok_mv(&mut d, 1, 23, -ONE / 2);
    settle(&mut d);
    set(&mut d, false, 0).unwrap();
    ok_mv(&mut d, 1, 3, ONE);
    settle(&mut d);
    check_mirror(&d);
}

#[test]
fn stops_while_joined_keep_members_on_their_derived_positions() {
    let mut d = dev();
    spread(&mut d);
    set(&mut d, true, 0b0100).unwrap();
    // Halt mid-move: every member stops on the same sample.
    ok_mv(&mut d, 1, 200, ONE / 3);
    run_for(&mut d, 500);
    d.halt();
    run_for(&mut d, 100);
    assert!((1..4).all(|m| !pos(&d, m).moving));
    // A triggered stop through the leader's stop group.
    let g = GroupRef { group: 2, seq: 1 };
    d.group_join(GroupJoin {
        group: g,
        motors: 0b0010,
        keepalive_ticks: 0,
    })
    .unwrap();
    d.trigger_arm(TriggerArm {
        group: g,
        condition: TriggerCondition::Digital {
            input: 0,
            level: true,
            min_ticks: 0,
        },
        alive_ticks: 0,
    })
    .unwrap();
    ok_mv(&mut d, 1, 200, -ONE / 3);
    run_for(&mut d, 700);
    // No input source in the mock: stop by the host relay instead.
    let mut buf = [0u8; BUF];
    let n = encode(&mut buf, GroupStopTopic::TOPIC_ID, 1, &g).unwrap();
    let mut o = Out::default();
    d.handle(&buf[..n], &mut o);
    run_for(&mut d, 100);
    assert!((1..4).all(|m| !pos(&d, m).moving));
    let _: DisarmAck = reply(&mut d, GroupDisarmEp::REQ_ID, GroupDisarmEp::RESP_ID, &g);
    // A fault mid-move: the same.
    ok_mv(&mut d, 1, 200, ONE / 3);
    run_for(&mut d, 300);
    d.raise_fault(Fault {
        source: FaultSource::System,
        code: FaultCode::InternalError,
        severity: Severity::StopMotion,
        tick: 0,
        detail: 0,
    });
    run_for(&mut d, 100);
    assert!((1..4).all(|m| !pos(&d, m).moving));
    assert_eq!(get(&mut d).joined, 1, "a fault leaves the grouping");
    d.clear_fault();
    // Split and move each member on its own from where it stands.
    set(&mut d, false, 0).unwrap();
    for m in 1..4 {
        ok_mv(&mut d, m, 6, ONE / 2);
    }
    settle(&mut d);
    check_mirror(&d);
}
