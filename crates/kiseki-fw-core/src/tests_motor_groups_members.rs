// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Motor groups, the members' side (K-822 fix round): every
//! motor-addressed request against a joined follower and a joined leader,
//! idle and while the group moves; the follower's driver while its group
//! moves (release and register writes); the leader's stream start against
//! its members' drivers; the switch racing a leader stream start in L;
//! the defence-in-depth paths of M; random join, split, move and halt
//! sequences. Board: the mock of `tests_motor_groups`, here with
//! TMC2209s on a register bus.
extern crate std;
use crate::ctx::{self, LinkCtx, MotionCtx};
use crate::preempt::{self, Point};
use crate::tests_motor_groups::*;
use crate::*;
use core::cell::RefCell;
use kiseki_motion_eval::{ONE, Segment, prepare};
use std::boxed::Box;
use std::format;
use std::rc::Rc;
use std::string::String;
use std::vec::Vec;

/// [`reply`] with the driver bus served: a register job the request
/// queued is run (a write reads back its value) before the reply is taken.
fn ask<T: for<'a> serde::Deserialize<'a>>(
    d: &mut Dev,
    key: WireKey,
    resp: WireKey,
    body: &impl Serialize,
) -> T {
    let mut buf = [0u8; BUF];
    let n = encode(&mut buf, key, 1, body).unwrap();
    let mut o = Out::default();
    d.handle(&buf[..n], &mut o);
    if let Some(job) = d.take_driver_job() {
        d.finish_driver_job(Ok(job.write.unwrap_or(0)), &mut o);
    }
    let mut v: Vec<T> = o.take(resp);
    assert_eq!(v.len(), 1);
    v.remove(0)
}

fn reg(d: &mut Dev, motor: u8, reg: u8, write: Option<u32>) -> DriverRegResult {
    let r = DriverReg { motor, reg, write };
    ask(d, DriverRegEp::REQ_ID, DriverRegEp::RESP_ID, &r)
}

fn configured(d: &mut Dev, motor: u8, configured: bool) -> ConfiguredResult {
    let r = DriverConfigured { motor, configured };
    ask(
        d,
        DriverConfiguredEp::REQ_ID,
        DriverConfiguredEp::RESP_ID,
        &r,
    )
}

/// Write GCONF and mark the driver configured (the motor released).
fn configure(d: &mut Dev, motor: u8) {
    reg(d, motor, 0, Some(0x1C0)).unwrap();
    configured(d, motor, true).unwrap();
}

fn enable(d: &mut Dev, motor: u8, enable: bool) -> EnableResult {
    d.motor_enable(MotorEnable { motor, enable })
}

/// Motors 0, 1 and 2 on a TMC2209 bus (motor 3 without one), every driver
/// configured and every motor enabled.
fn dev_bus() -> Dev {
    let mut d = Device::new(
        Mock {
            bus: 0b0111,
            ..Mock::default()
        },
        cfg(),
    );
    d.hal_mut().now = 1000;
    for m in 0..3 {
        configure(&mut d, m);
    }
    for m in 0..4 {
        enable(&mut d, m, true).unwrap();
    }
    d
}

/// A stream start without its end (the stream stays open) of `n` samples.
fn start_open(d: &mut Dev, motor: u8, n: u32, d1: i64) -> EnqueueResult {
    let w = Segment::from_internal(n, d1, 0, 0);
    let s = StreamStart {
        motor,
        seq: 0,
        start: d.hal().now.wrapping_add(MT),
        end: false,
        segment: WireSegment {
            duration: n,
            d1: w.d1,
            d2: 0,
            d3: 0,
        },
    };
    reply(d, StartStream::REQ_ID, StartStream::RESP_ID, &s)
}

fn rest(motor: u8, seq: u8) -> EnqueueSegment {
    EnqueueSegment {
        motor,
        seq,
        segment: WireSegment {
            duration: 1,
            d1: 0,
            d2: 0,
            d3: 0,
        },
    }
}

/// Group 0 joined; with `moving`, the leader (1) and the ungrouped motor
/// (0) each run an open stream (start sent, no end yet) a while in.
fn joined_dev(moving: bool) -> Dev {
    let mut d = dev_bus();
    set(&mut d, true, 0).unwrap();
    if moving {
        start_open(&mut d, 0, 400, ONE / 2).unwrap();
        start_open(&mut d, 1, 400, ONE / 2).unwrap();
        run_for(&mut d, 100);
        assert!(pos(&d, 1).moving && pos(&d, 2).moving && pos(&d, 0).moving);
    }
    d
}

/// One motor-addressed request, answered as a string (positions as
/// `moving`/`enabled` only).
type Req = fn(&mut Dev, u8) -> String;

/// Every motor-addressed request of `kiseki-proto` (and the variants of
/// each that take different paths).
const REQUESTS: &[(&str, Req)] = &[
    ("motion/start", |d, m| {
        format!("{:?}", start_open(d, m, 10, ONE).map(|_| ()))
    }),
    ("motion/enq", |d, m| {
        let r: EnqueueResult = reply(d, Enqueue::REQ_ID, Enqueue::RESP_ID, &rest(m, 1));
        format!("{:?}", r.map(|_| ()))
    }),
    ("motion/end", |d, m| {
        let r: EnqueueResult = reply(d, EnqueueEnd::REQ_ID, EnqueueEnd::RESP_ID, &rest(m, 1));
        format!("{:?}", r.map(|_| ()))
    }),
    ("motion/pos", |d, m| {
        let r: PositionResult = reply(
            d,
            Position::REQ_ID,
            Position::RESP_ID,
            &GetPosition { motor: m },
        );
        format!("{:?}", r.map(|p| (p.moving, p.enabled)))
    }),
    ("motor/enable off", |d, m| {
        format!("{:?}", enable(d, m, false).map(|a| a.enabled))
    }),
    ("motor/enable on", |d, m| {
        format!("{:?}", enable(d, m, true).map(|a| a.enabled))
    }),
    ("driver/info", |d, m| {
        let r: DriverInfoResult = ask(d, DriverInfoEp::REQ_ID, DriverInfoEp::RESP_ID, &m);
        format!("{:?}", r.map(|i| i.configured))
    }),
    ("driver/reg read", |d, m| {
        format!("{:?}", reg(d, m, 0x6C, None).map(|_| ()))
    }),
    ("driver/reg write IHOLD_IRUN", |d, m| {
        format!("{:?}", reg(d, m, 0x10, Some(0x1F10)).map(|_| ()))
    }),
    ("driver/reg write CHOPCONF", |d, m| {
        format!("{:?}", reg(d, m, 0x6C, Some(0x1000_0053)).map(|_| ()))
    }),
    ("driver/reg write VACTUAL", |d, m| {
        format!("{:?}", reg(d, m, 0x22, Some(0)).map(|_| ()))
    }),
    ("driver/configured false", |d, m| {
        format!("{:?}", configured(d, m, false))
    }),
    ("driver/configured true", |d, m| {
        format!("{:?}", configured(d, m, true))
    }),
    ("group/join", |d, m| {
        let r = d.group_join(GroupJoin {
            group: GroupRef { group: 3, seq: 1 },
            motors: 1 << m,
            keepalive_ticks: 0,
        });
        format!("{:?}", r.map(|_| ()))
    }),
];

/// What each request answers, per state: (request, idle: ungrouped motor
/// 0, leader 1, follower 2; moving: the same three). The ungrouped motor
/// is the reference: a leader answers as it does, a follower as it does
/// in its leader's state except for its own streams and stop groups
/// (`Grouped`).
const EXPECTED: &[(&str, [&str; 3], [&str; 3])] = &[
    (
        "motion/start",
        ["Ok(())", "same", "Err(Grouped)"],
        ["Err(BadStart)", "same", "Err(Grouped)"],
    ),
    (
        "motion/enq",
        ["Err(BadStart)", "same", "Err(Grouped)"],
        ["Ok(())", "same", "Err(Grouped)"],
    ),
    (
        "motion/end",
        ["Err(BadStart)", "same", "Err(Grouped)"],
        ["Ok(())", "same", "Err(Grouped)"],
    ),
    (
        "motion/pos",
        ["Ok((false, true))", "same", "same"],
        ["Ok((true, true))", "same", "same"],
    ),
    (
        "motor/enable off",
        ["Ok(false)", "same", "same"],
        ["Err(Busy)", "same", "same"],
    ),
    (
        "motor/enable on",
        ["Ok(true)", "same", "same"],
        ["Ok(true)", "same", "same"],
    ),
    (
        "driver/info",
        ["Ok(true)", "same", "same"],
        ["Ok(true)", "same", "same"],
    ),
    (
        "driver/reg read",
        ["Ok(())", "same", "same"],
        ["Ok(())", "same", "same"],
    ),
    (
        "driver/reg write IHOLD_IRUN",
        ["Ok(())", "same", "same"],
        ["Err(MotorActive)", "same", "same"],
    ),
    (
        "driver/reg write CHOPCONF",
        ["Ok(())", "same", "same"],
        ["Err(MotorActive)", "same", "same"],
    ),
    (
        "driver/reg write VACTUAL",
        ["Err(MotorActive)", "same", "same"],
        ["Err(MotorActive)", "same", "same"],
    ),
    (
        "driver/configured false",
        ["Ok(())", "same", "same"],
        ["Err(MotorActive)", "same", "same"],
    ),
    (
        "driver/configured true",
        ["Err(MotorActive)", "same", "same"],
        ["Err(MotorActive)", "same", "same"],
    ),
    (
        "group/join",
        ["Ok(())", "same", "Err(Grouped)"],
        ["Err(MotorBusy)", "same", "Err(Grouped)"],
    ),
];

/// Every motor-addressed request against the ungrouped motor, a joined
/// leader and a joined follower, idle and while the group (and the
/// ungrouped motor) moves, each on a fresh device; then the group runs
/// out and no member's STEP output played with its driver off.
#[test]
fn every_motor_request_against_joined_members() {
    assert_eq!(REQUESTS.len(), EXPECTED.len());
    for ((name, req), (ename, idle, moving)) in REQUESTS.iter().zip(EXPECTED) {
        assert_eq!(name, ename);
        for (state, exp) in [(false, idle), (true, moving)] {
            for (k, motor) in [0u8, 1, 2].into_iter().enumerate() {
                let mut d = joined_dev(state);
                let got = req(&mut d, motor);
                let want = if exp[k] == "same" { exp[0] } else { exp[k] };
                assert_eq!(
                    got,
                    want,
                    "{name} to motor {motor}, {}",
                    if state { "moving" } else { "idle" }
                );
                if state {
                    // The streams are open: run on a while, then halt.
                    run_for(&mut d, 50);
                    d.halt();
                }
                settle(&mut d);
                assert_eq!(
                    d.hal().stepped_released,
                    [0; 4],
                    "{name} to motor {motor}: stepped with a driver off"
                );
                check_mirror(&d);
            }
        }
    }
}

/// Finding 2 of the review: `kiseki/driver/configured` false on a
/// follower while its group moves is refused as for a moving motor, and
/// the follower's driver stays on until the stream ends.
#[test]
fn follower_unconfigure_refused_while_group_moves() {
    let mut d = dev_bus();
    set(&mut d, true, 0).unwrap();
    ok_mv(&mut d, 1, 200, ONE / 2);
    run_for(&mut d, 300);
    assert!(pos(&d, 2).moving);
    assert_eq!(configured(&mut d, 2, false), Err(DriverError::MotorActive));
    run_for(&mut d, 50);
    assert!(d.hal().en[2] && pos(&d, 1).moving);
    settle(&mut d);
    assert_eq!(d.hal().stepped_released, [0; 4]);
    // Idle: accepted, and it releases the driver.
    assert_eq!(configured(&mut d, 2, false), Ok(()));
    assert!(!d.hal().en[2]);
}

/// Finding 3 of the review: a register write (here CHOPCONF, which
/// carries MRES) to a follower while its group moves is `MotorActive`.
#[test]
fn follower_register_write_refused_while_group_moves() {
    let mut d = dev_bus();
    set(&mut d, true, 0).unwrap();
    ok_mv(&mut d, 1, 200, ONE / 2);
    run_for(&mut d, 300);
    assert!(pos(&d, 2).moving);
    assert_eq!(
        reg(&mut d, 2, 0x6C, Some(0x1000_0053)),
        Err(DriverError::MotorActive)
    );
    assert_eq!(reg(&mut d, 2, 0x6C, None).map(|_| ()), Ok(()), "reads pass");
    settle(&mut d);
    assert_eq!(reg(&mut d, 2, 0x6C, Some(0x1000_0053)).map(|_| ()), Ok(()));
}

/// The motion core ignores a release of a follower while its group moves
/// even when one reaches it (the link core refuses the request first;
/// this is the second guard).
#[test]
fn motion_core_keeps_a_moving_followers_driver() {
    let mut d = dev_bus();
    set(&mut d, true, 0).unwrap();
    ok_mv(&mut d, 1, 200, ONE / 2);
    run_for(&mut d, 300);
    d.sh.link().send_m(crate::motion::MotionCmd::Release(2));
    run_for(&mut d, 50);
    assert!(d.hal().en[2], "released mid-move");
    settle(&mut d);
    assert_eq!(d.hal().stepped_released, [0; 4]);
    // Idle: the same command releases it.
    d.sh.link().send_m(crate::motion::MotionCmd::Release(2));
    run_for(&mut d, 1);
    assert!(!d.hal().en[2]);
}

/// Claim 5's configured half: a joined leader's stream start needs every
/// member's driver configured and without a write pending
/// (`DriverUnconfigured`), checked before the member's enable.
#[test]
fn leader_start_needs_member_drivers_configured() {
    let mut d = dev_bus();
    set(&mut d, true, 0).unwrap();
    // Member 2 marked unconfigured (released by it): `DriverUnconfigured`,
    // not `MotorDisabled`.
    configured(&mut d, 2, false).unwrap();
    assert_eq!(
        start_open(&mut d, 1, 4, ONE),
        Err(EnqueueError::DriverUnconfigured)
    );
    configure(&mut d, 2);
    enable(&mut d, 2, true).unwrap();
    // A retune write to member 2 still on the bus.
    let mut buf = [0u8; BUF];
    let w = DriverReg {
        motor: 2,
        reg: 0x10,
        write: Some(0x1F10),
    };
    let n = encode(&mut buf, DriverRegEp::REQ_ID, 1, &w).unwrap();
    let mut o = Out::default();
    d.handle(&buf[..n], &mut o);
    assert_eq!(
        start_open(&mut d, 1, 4, ONE),
        Err(EnqueueError::DriverUnconfigured)
    );
    let job = d.take_driver_job().unwrap();
    d.finish_driver_job(Ok(job.write.unwrap()), &mut o);
    ok_mv(&mut d, 1, 4, ONE);
    settle(&mut d);
    assert_eq!(d.hal().played, [0, 4, 4, 4]);
}

/// A segment in a joined follower's ring at its current epoch (L never
/// pushes one: it refuses `Grouped`, and a push racing the join carries
/// the old epoch) is dropped by M, never run on the follower's own
/// evaluator (the mock panics on a follower's own sample).
#[test]
fn motion_core_drops_a_followers_own_segment() {
    let mut d = dev_bus();
    set(&mut d, true, 0).unwrap();
    let tail = pos(&d, 2).position;
    let seg = Segment::from_internal(8, ONE, 0, 0);
    let q = Queued {
        prep: prepare(tail, &seg).unwrap(),
        seq: 0,
        end: false,
        start_at: d.hal().now.wrapping_add(MT),
        is_start: true,
        epoch: d.sh.epoch_for_test(2),
        at: pos_check(tail),
    };
    assert!(d.sh.link().push_seg(2, q));
    run_for(&mut d, 100);
    assert_eq!(d.sh.seg_len(2), 0);
    assert!(!pos(&d, 2).moving);
    assert_eq!(d.hal().played, [0; 4]);
}

/// A switch publishes a follower's stop position (L's tail, what it
/// resynchronises to) as its derived position, not its idle evaluator's.
/// While joined the group's moves do not refresh it (a follower takes no
/// segment); the split publishes it again.
#[test]
fn follower_tail_is_its_derived_position() {
    let mut d = dev_bus();
    spread(&mut d);
    set(&mut d, true, 0b1000).unwrap();
    for m in [2u8, 3] {
        let mut prep = EnqueuePrep::<4>::new();
        let s = StreamStart {
            motor: m,
            seq: 0,
            start: d.hal().now.wrapping_add(MT),
            end: false,
            segment: WireSegment {
                duration: 4,
                d1: 0,
                d2: 0,
                d3: 0,
            },
        };
        let mut buf = [0u8; BUF];
        let n = encode(&mut buf, StartStream::REQ_ID, 1, &s).unwrap();
        let mut o = Out::default();
        d.handle_prepared(&buf[..n], None, &mut prep, &mut o);
        let r: Vec<EnqueueResult> = o.take(StartStream::RESP_ID);
        assert_eq!(r, [Err(EnqueueError::Grouped)]);
        assert_eq!(prep.tail(m), Some(pos(&d, m).position), "motor {m}");
    }
}

// ------------------------------------------------------------ the race

type MC = MotionCtx<'static, 4, 4, 0>;
type LC = LinkCtx<'static, 4, 4, 0>;

/// The split contexts on one thread: L here, M (with its own board) in a
/// cell the preemption hook can run.
struct Split {
    l: LC,
    lh: Mock,
    m: Rc<RefCell<(MC, Mock)>>,
    out: Out,
}

impl Split {
    fn new() -> Self {
        // Leaked: a context borrows its `Shared` for as long as it lives,
        // and the hook must be `'static` (as on a chip, where it is a
        // static). Not a Miri test.
        let sh: &'static mut Shared<4, 4> = Box::leak(Box::default());
        let lh = Mock {
            now: 1000,
            ..Mock::default()
        };
        let m_core: &'static mut core::mem::MaybeUninit<MotionStore<4, 4, 0>> =
            Box::leak(Box::new(core::mem::MaybeUninit::uninit()));
        let (m, l) = ctx::split(sh, m_core, &lh, cfg());
        let mh = Mock {
            now: 1000,
            ..Mock::default()
        };
        Self {
            l,
            lh,
            m: Rc::new(RefCell::new((m, mh))),
            out: Out::default(),
        }
    }

    /// One motion interrupt.
    fn tick(m: &RefCell<(MC, Mock)>) {
        let mut g = m.borrow_mut();
        let (m, h) = &mut *g;
        h.now = h.now.wrapping_add(1);
        m.tick(h);
    }

    fn now(&self) -> Tick {
        self.m.borrow().1.now
    }

    /// L handles a request without waiting for `ready` first.
    fn send(&mut self, key: WireKey, body: &impl Serialize) {
        self.lh.now = self.now();
        let mut buf = [0u8; BUF];
        let n = encode(&mut buf, key, 1, body).unwrap();
        let now = self.lh.now;
        self.l.handle(&mut self.lh, &buf[..n], now, &mut self.out);
    }

    /// Run the interrupt and L's pump until L is ready (bounded).
    fn sync(&mut self) {
        for _ in 0..100 {
            if self.l.ready() {
                return;
            }
            Self::tick(&self.m);
            self.l.pump(&mut self.out);
        }
        panic!("never ready");
    }

    fn ask<T: for<'a> serde::Deserialize<'a>>(
        &mut self,
        key: WireKey,
        resp: WireKey,
        body: &impl Serialize,
    ) -> T {
        self.send(key, body);
        self.sync();
        let mut v: Vec<T> = self.out.take(resp);
        assert_eq!(v.len(), 1);
        v.remove(0)
    }
}

/// The leader's epoch bump at a switch (review M22): a leader stream
/// start L checks with the follower word of a split group (no member
/// checks), and the join lands in M before L pushes. The bump makes the
/// push stale: refused, never run with a member released. Unreachable on
/// the boards (L handles a request only once M took the previous one in,
/// `LinkCtx::ready`); this test sends the start without waiting.
#[test]
fn leader_start_racing_a_join_is_refused() {
    let mut s = Split::new();
    for motor in 0..3 {
        let r: EnableResult = s.ask(
            MotorEnableEp::REQ_ID,
            MotorEnableEp::RESP_ID,
            &MotorEnable {
                motor,
                enable: true,
            },
        );
        r.unwrap();
    }
    // Member 3 stays released. The join is sent, M has not taken it in.
    let join = MotorGroupSet {
        group: 0,
        joined: true,
        invert: 0,
    };
    s.send(MotorGroupSetEp::REQ_ID, &join);
    let armed = Rc::new(core::cell::Cell::new(true));
    let hook = {
        let (m, armed) = (s.m.clone(), armed.clone());
        preempt::set(Box::new(move |p| {
            if p == Point::GroupMembers && armed.replace(false) {
                Split::tick(&m);
            }
        }))
    };
    let st = StreamStart {
        motor: 1,
        seq: 0,
        start: s.now().wrapping_add(5 * MT),
        end: false,
        segment: WireSegment {
            duration: 20,
            d1: Segment::from_internal(20, ONE, 0, 0).d1,
            d2: 0,
            d3: 0,
        },
    };
    s.send(StartStream::REQ_ID, &st);
    drop(hook);
    assert!(!armed.get(), "the preemption point was not reached");
    let r: Vec<EnqueueResult> = s.out.take(StartStream::RESP_ID);
    assert_eq!(r, [Err(EnqueueError::QueueFull)], "stale epoch");
    s.sync();
    let j: Vec<MotorGroupResult> = s.out.take(MotorGroupSetEp::RESP_ID);
    assert_eq!(j.len(), 1);
    assert_eq!(j[0].map(|g| g.joined), Ok(1));
    for _ in 0..200 {
        Split::tick(&s.m);
    }
    assert_eq!(s.m.borrow().1.played, [0; 4], "nothing ran");
    // In order, the same start is refused for the released member.
    let st = StreamStart {
        start: s.now().wrapping_add(5 * MT),
        ..st
    };
    let r: EnqueueResult = s.ask(StartStream::REQ_ID, StartStream::RESP_ID, &st);
    assert_eq!(r, Err(EnqueueError::MotorDisabled));
}

// ------------------------------------------------------------ random

/// Deterministic xorshift.
struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// Random joins and splits (each inversion mask), moves of every motor at
/// fractional speeds both ways (refused `Grouped` for followers), a switch
/// attempt mid-move (`Busy`), random halts: the mirror relation (played
/// steps = whole microsteps of the reported position) at every device
/// tick, every refusal the expected one. Fixed seeds.
#[test]
fn random_sequences_keep_the_mirror() {
    for seed in 1..=16u64 {
        let mut rng = Rng::new(seed);
        let mut d = dev();
        let mut joined = false;
        let mut invert = 0u8;
        for _ in 0..40 {
            match rng.below(8) {
                0 | 1 => {
                    let inv = [0u8, 0b0100, 0b1000, 0b1100][rng.below(4) as usize];
                    let r = set(&mut d, true, inv);
                    if joined && inv != invert {
                        assert_eq!(r, Err(MotorGroupError::Mismatch));
                    } else {
                        r.unwrap();
                        joined = true;
                        invert = inv;
                    }
                }
                2 => {
                    set(&mut d, false, 0).unwrap();
                    joined = false;
                }
                _ => {
                    let m = rng.below(4) as u8;
                    let n = 1 + rng.below(60) as u32;
                    let num = rng.below(9) as i64 - 4;
                    let den = 1 + rng.below(7) as i64;
                    let d1 = num * ONE / den + rng.below(1000) as i64;
                    let at = d.hal().now.wrapping_add(MT * (1 + rng.below(3) as u32));
                    let [a, b] = mv(&mut d, m, at, n, d1);
                    if joined && (m == 2 || m == 3) {
                        assert_eq!(a, Err(EnqueueError::Grouped));
                        assert_eq!(b, Err(EnqueueError::Grouped));
                        continue;
                    }
                    a.unwrap();
                    b.unwrap();
                    run_for(&mut d, rng.below(u64::from(n) * u64::from(MT)) as u32);
                    if pos(&d, m).moving {
                        assert_eq!(set(&mut d, !joined, 0), Err(MotorGroupError::Busy));
                        if rng.below(4) == 0 {
                            d.halt();
                        }
                    }
                    settle(&mut d);
                }
            }
            check_mirror(&d);
        }
        // Positions stay the device's: a final split, a move of each motor.
        set(&mut d, false, 0).unwrap();
        for m in 0..4 {
            ok_mv(&mut d, m, 3, ONE / 3);
        }
        settle(&mut d);
        check_mirror(&d);
    }
}
