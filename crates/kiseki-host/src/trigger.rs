// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Triggered moves: homing and probing (see `docs/triggered-stops.md`).
//!
//! [`run`] arms a stop group on every member device, arms the trigger,
//! sends the whole move (an ordinary stream planned to rest at the maximum
//! distance), waits for the outcome while the [`Hub`] relays stops and
//! keepalives, disarms everything whatever happened, and reports where each
//! motor was at the trigger tick (from the bit-exact mirror), where it
//! stopped (read back from the device), the overshoot, and the measured stop
//! latency.

use crate::clock::ClockModel;
use crate::motion::Mirror;
use crate::relay::{Hub, Route};
use crate::{Client, Event, HostError};
use kiseki_link::BlockingLink;
use kiseki_motion_eval::RawPosition;
use kiseki_proto::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A connected device: client, identity and clock model.
pub struct Device<L> {
    /// Client.
    pub client: Client<L>,
    /// Identify reply.
    pub info: DeviceInfo,
    /// Clock model (keep it fresh with [`Device::sync_clock`]).
    pub clock: ClockModel,
    /// This device's own uncertainty limit for a triggered move, instead
    /// of the move's [`ClockPolicy::max_uncertainty`] (`None`: the
    /// policy's).
    pub max_uncertainty: Option<Duration>,
}

impl<L: BlockingLink> Device<L>
where
    L::Error: std::fmt::Debug,
{
    /// Identify and take `samples` clock samples.
    pub fn connect(client: Client<L>, samples: usize) -> Result<Self, HostError> {
        let (client, info) = Self::identified(client)?;
        Self::start(client, info, samples)
    }

    /// The first half of [`Device::connect`]: identify only. A caller that
    /// must refuse a device by its identity (the id in the reply) checks it
    /// here, before any clock sample is exchanged.
    pub fn identified(mut client: Client<L>) -> Result<(Client<L>, DeviceInfo), HostError> {
        let info = client.identify()?;
        Ok((client, info))
    }

    /// The second half of [`Device::connect`]: take `samples` clock samples
    /// from a client that [`Device::identified`] returned.
    pub fn start(client: Client<L>, info: DeviceInfo, samples: usize) -> Result<Self, HostError> {
        let clock = ClockModel::new(info.caps.tick_rate_hz, client.clock());
        let mut d = Self {
            client,
            info,
            clock,
            max_uncertainty: None,
        };
        d.sync_clock(samples, Duration::from_millis(2))?;
        Ok(d)
    }

    /// Add `n` clock samples, `gap` apart on average: each wait is
    /// `gap` less half a USB frame plus a random 0 to 1 frame
    /// ([`crate::clock::sample_dither`]), and the first sample waits a
    /// random 0 to 1 frame, so the samples meet different phases of the
    /// link's poll frame (ksk-23tv) and a burst takes as long as before.
    pub fn sync_clock(&mut self, n: usize, gap: Duration) -> Result<(), HostError> {
        let half = crate::clock::SAMPLE_DITHER_MAX / 2;
        for i in 0..n {
            let base = if i == 0 {
                Duration::ZERO
            } else {
                gap.saturating_sub(half)
            };
            let wait = base + crate::clock::sample_dither(self.client.clock());
            self.client.clock().sleep(wait);
            let (t0, tick, t1) = self.client.clock_sample()?;
            self.clock.add(t0, tick, t1);
        }
        Ok(())
    }
}

/// Keepalive of a group that spans devices. The sensor device sends an
/// alive every `interval`; a motor device stops the group and faults after
/// `timeout` without one. Converted to each device's ticks at arm time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Keepalive {
    /// Alive interval on the sensor device.
    pub interval: Duration,
    /// Timeout on the motor devices.
    pub timeout: Duration,
}

impl Default for Keepalive {
    /// PROPOSED defaults: 10 ms interval, 50 ms timeout (five intervals).
    /// After a lost sensor device a 10 mm/s homing move travels at most
    /// about 0.5 mm more; a false stop needs the relay to stall 50 ms.
    fn default() -> Self {
        Self {
            interval: Duration::from_millis(10),
            timeout: Duration::from_millis(50),
        }
    }
}

/// When a device's clock model is good enough for a triggered move.
/// Defaults: re-sync when the newest sample is older than 1 s (PROPOSED) or
/// the estimated uncertainty is above 350 µs (user decision 2026-12-02; a
/// device may carry its own limit, [`Device::max_uncertainty`]); give up (error) if 3 re-syncs
/// of 8 samples do not get it under the bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockPolicy {
    /// Re-sync when the newest clock sample is older.
    pub max_age: Duration,
    /// Re-sync (then refuse) above this uncertainty (host time). Only for
    /// devices without their own limit: a device's
    /// [`Device::max_uncertainty`] REPLACES this value (it does not
    /// tighten it), and the machine layer sets one on every device, so
    /// there this field has no effect.
    pub max_uncertainty: Duration,
    /// Samples per re-sync.
    pub resync_samples: usize,
    /// Re-sync attempts before [`HostError::ClockQuality`].
    pub attempts: usize,
    /// Clock samples taken on every involved device right after the move,
    /// before the trigger tick is converted: the trigger instant then lies
    /// between samples (interpolation) instead of up to the move's length
    /// past the newest one, where the rate error dominated.
    pub post_samples: usize,
}

impl Default for ClockPolicy {
    fn default() -> Self {
        Self {
            max_age: Duration::from_secs(1),
            max_uncertainty: Duration::from_micros(350),
            resync_samples: 8,
            attempts: 3,
            post_samples: 8,
        }
    }
}

impl Keepalive {
    /// Check the parameters: both nonzero, timeout longer than the interval.
    pub fn validate(&self) -> Result<(), HostError> {
        if self.interval.is_zero() || self.timeout.is_zero() || self.timeout <= self.interval {
            return Err(HostError::Invalid(format!(
                "keepalive interval {:?} / timeout {:?}: need 0 < interval < timeout",
                self.interval, self.timeout
            )));
        }
        Ok(())
    }
}

/// One motor's part of the move.
#[derive(Debug, Clone)]
pub struct MotorMove {
    /// Device index (position in the device slice; hub link index).
    pub device: usize,
    /// Motor on that device.
    pub motor: u8,
    /// The stream, planned to rest at the maximum distance. All of it is
    /// queued up front, so at most `queue_depth` segments.
    pub segments: Vec<WireSegment>,
}

/// The trigger source.
#[derive(Debug, Clone, Copy)]
pub struct TriggerSource {
    /// Device index.
    pub device: usize,
    /// Condition.
    pub condition: TriggerCondition,
}

/// A triggered move.
#[derive(Debug, Clone)]
pub struct TriggeredMove {
    /// The arming; bump `seq` for every move.
    pub group: GroupRef,
    /// Member motors and their streams.
    pub motors: Vec<MotorMove>,
    /// Trigger.
    pub trigger: TriggerSource,
    /// Keepalive (used only when the group spans devices).
    pub keepalive: Keepalive,
    /// Time from arming to the stream start (covers queuing the move).
    /// [`run`] lengthens it to three times the members' segment requests
    /// at each device's least measured round trip plus 20 ms when that is
    /// more (the requests are sequential: a slow up-link costs its round
    /// trip per segment, ksk-6kxy).
    pub lead: Duration,
    /// How long to wait after the planned end for a late trigger or stop
    /// report before disarming.
    pub settle: Duration,
    /// Clock model requirements.
    pub clock: ClockPolicy,
    /// Abort flag: once set, [`run`] stops the group's motors, disarms and
    /// returns [`HostError::Aborted`] (checked throughout the arming,
    /// queuing and the wait for the trigger).
    pub abort: Option<Arc<AtomicBool>>,
}

impl TriggeredMove {
    /// A move with default keepalive, 100 ms lead and 50 ms settle.
    pub fn new(group: GroupRef, motors: Vec<MotorMove>, trigger: TriggerSource) -> Self {
        Self {
            group,
            motors,
            trigger,
            keepalive: Keepalive::default(),
            lead: Duration::from_millis(100),
            settle: Duration::from_millis(50),
            clock: ClockPolicy::default(),
            abort: None,
        }
    }

    fn aborted(&self) -> Result<(), HostError> {
        match &self.abort {
            Some(a) if a.load(Ordering::Relaxed) => Err(HostError::Aborted),
            _ => Ok(()),
        }
    }
}

/// How the move ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The trigger fired; motors stopped.
    Triggered,
    /// Full travel without a trigger (not a fault).
    NotTriggered,
    /// Nothing moved: the condition held at arm time (the arm was
    /// refused; no trigger tick, no stops), or the trigger fired after the
    /// arm but before any member ran a sample of its stream (K-798: the
    /// trigger tick and the stops are reported, every motor is at its
    /// start, and [`TriggeredReport::late_steps`] is `None`).
    AlreadyTriggered,
    /// A device faulted (for example [`FaultCode::KeepaliveLost`]).
    /// The fault stays latched on the device.
    Fault(Fault),
    /// The trigger fired but these motor devices recorded no stop for the
    /// arming (their motors were then stopped by the disarm, if moving).
    /// Not a clean trigger: the reference is still computed, but the stop
    /// path failed.
    StopUnconfirmed(Vec<usize>),
    /// No trigger, and members were still moving at the hard deadline
    /// (planned end + settle + 2 s); the disarm stopped them. Not a clean
    /// end of travel: clock estimate or device far off.
    StoppedAtDeadline,
}

/// Per-motor result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotorResult {
    /// Device index.
    pub device: usize,
    /// Motor.
    pub motor: u8,
    /// Device tick of the stream start.
    pub start_tick: Tick,
    /// The same, extended (non-wrapping): taken from the clock model when
    /// the stream was queued, so it stays right however long the move ran
    /// (a wire tick extended near "now" after a move longer than half the
    /// tick wrap lands one wrap late).
    pub start_tick_ext: u64,
    /// Position before the move.
    pub start_position: RawPosition,
    /// Planned end position (full travel).
    pub planned_end: RawPosition,
    /// The trigger tick converted to this motor's device (extended ticks,
    /// fractional).
    pub trigger_tick: Option<f64>,
    /// Position at the trigger tick from the mirror (the reference).
    pub at_trigger: Option<RawPosition>,
    /// Position read back after the move (checked bit-exactly against the
    /// mirror).
    pub final_position: RawPosition,
    /// Samples the device ran of this move's stream (0 when the stream
    /// never ran: the device then still reports its previous stream's).
    pub final_stream_ticks: u32,
    /// `final_position - at_trigger`.
    pub overshoot: Option<i128>,
    /// Uncertainty of `at_trigger` in microsteps: the clock uncertainty of
    /// the trigger instant (see [`TriggeredReport::reference_uncertainty`])
    /// times this motor's speed at that instant. Excludes the sampling
    /// quantisation (one motion tick of travel on each device).
    pub at_trigger_uncertainty: Option<f64>,
}

/// Per motor-device stop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeviceStop {
    /// Device index.
    pub device: usize,
    /// Stop tick on that device.
    pub tick: Tick,
    /// Cause.
    pub cause: StopCause,
    /// Stop tick minus the trigger tick (converted to this device), in
    /// seconds of host time.
    pub latency: Option<f64>,
}

/// How long [`run`] waits at least for the sensor device's group list
/// after a wait with no trigger (K-355): many round trips on USB or CAN
/// (1 to 3 ms each), far less than the client timeout, so a silent sensor
/// device costs this plus the disarm's client timeout. On a link that was
/// slower already before the move the wait is [`GROUP_LIST_TIMEOUT_RTTS`]
/// of its recent round trips, up to the client timeout. A reply that comes
/// later still counts: it arrives in front of the disarm ack and is taken
/// from the events after the disarm. PROPOSED.
pub const GROUP_LIST_TIMEOUT: Duration = Duration::from_millis(50);

/// See [`GROUP_LIST_TIMEOUT`].
pub const GROUP_LIST_TIMEOUT_RTTS: u32 = 4;

/// Result of [`run`].
#[derive(Debug, Clone)]
pub struct TriggeredReport {
    /// Outcome.
    pub outcome: Outcome,
    /// Trigger tick on the sensor device.
    pub trigger_tick: Option<Tick>,
    /// Members.
    pub motors: Vec<MotorResult>,
    /// Stops per motor device.
    pub stops: Vec<DeviceStop>,
    /// Devices that did not answer the disarm.
    pub unreachable: Vec<usize>,
    /// Leftover armings found on member devices at the start and disarmed
    /// (device index, arming).
    pub recovered: Vec<(usize, GroupRef)>,
    /// The sensor device, when it no longer held the arming at the end of a
    /// wait with no trigger (halted or reset from outside mid-move: it
    /// could not fire). Asked with the device's group list before the
    /// disarm (a late reply counts); a list with no reply lists nothing here
    /// (see `unanswered`). Its motors, if any, may still have run to the
    /// planned end (K-355).
    pub lost_arming: Vec<usize>,
    /// The sensor device, when the outcome is [`Outcome::NotTriggered`] and
    /// it answered neither its group list (not even late, after
    /// [`GROUP_LIST_TIMEOUT`]) nor its disarm: whether it could still have
    /// fired is unknown, so "did not trigger" cannot be trusted (K-355).
    pub unanswered: Vec<usize>,
    /// Uncertainty of the trigger instant as mapped to the motor devices:
    /// sum of the sensor's and the worst motor device's clock uncertainty
    /// at that instant (zero when all motors are on the sensor device).
    /// Does not include a constant link-delay asymmetry, which no
    /// round-trip estimate can see.
    pub reference_uncertainty: Option<Duration>,
    /// The trigger fired, but a motor device's steps lagged its clock
    /// during the move by more than [`LATE_STEPS_MOTION_TICKS`] of its
    /// motion ticks where the trigger tick cannot account for it (see
    /// [`LateSteps`]): the positions at the trigger tick are not where the
    /// motors were, and a caller taking a reference from them must refuse
    /// it. `None` otherwise. Nothing else in the report changes.
    pub late_steps: Option<LateSteps>,
    /// Every motor device whose disarm reported a step lag above 0
    /// (`DisarmAck::max_lag`), whether or not it passed the bound or
    /// counts towards [`Self::late_steps`]: device index and lag. Empty
    /// when every motor device kept up; for logging (a lag is abnormal
    /// even under the bound).
    pub step_lags: Vec<(usize, Duration)>,
}

/// Largest step lag of a motor device, in its motion ticks, that a
/// triggered move's reference tolerates where the trigger tick does not
/// account for it: two motion ticks, the size of the sampling
/// quantisation the reference already carries (one motion tick on each
/// device). A device that keeps up reports 0; a lag needs a motion tick
/// that hit its catch-up cap (`docs/triggered-stops.md` "Late motion
/// ticks").
pub const LATE_STEPS_MOTION_TICKS: u32 = 2;

/// A motor device whose steps lagged its clock past the bound
/// ([`LATE_STEPS_MOTION_TICKS`]) during a triggered move whose trigger
/// tick cannot account for it: the trigger is on another device; it is
/// an eddy-probe trigger (whose correction on its own device is an
/// approximation); or the lagging device is the trigger's and the move
/// also has motors on another device (the stamp, shifted by the lag, is
/// wrong for those). A digital trigger on the device that carries every
/// motor of the move is stamped with the stepped-out position's tick by
/// the device and never gives this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LateSteps {
    /// Device index.
    pub device: usize,
    /// Its largest step lag while the group was armed.
    pub lag: Duration,
    /// The bound it passed.
    pub limit: Duration,
}

impl LateSteps {
    /// Why the reference is refused, for an error message (`device` is
    /// the device's name).
    pub fn reason(&self, device: &str) -> String {
        // Rounded: the limit is a whole number of motion ticks converted
        // through the measured clock rate, so truncating shows 99 for 100.
        let us = |d: Duration| (d.as_secs_f64() * 1e6).round() as u64;
        format!(
            "device `{device}` ran late during the move (its steps lagged its clock by {} us, limit {} us), so the position at the trigger is not known",
            us(self.lag),
            us(self.limit)
        )
    }
}

impl TriggeredReport {
    /// Largest measured stop latency over the motor devices.
    pub fn stop_latency(&self) -> Option<f64> {
        self.stops
            .iter()
            .filter_map(|s| s.latency)
            .fold(None, |a: Option<f64>, l| Some(a.map_or(l, |a| a.max(l))))
    }
}

struct Member {
    device: usize,
    motor: u8,
    mirror: Mirror,
    start_tick: Tick,
    /// `start_tick` extended, from the clock model at queue time.
    start_ext: u64,
    start_position: RawPosition,
    /// The device's `stream_ticks` before the move (of its previous
    /// stream): a member whose stream never ran still reports it.
    start_stream_ticks: u32,
    /// The device accepted the stream start. It may still have dropped it
    /// unrun (a stop that came before its motion context took it up).
    started: bool,
}

/// Run a triggered move. `devs[i]` is device `i`; when the group spans
/// devices, `hub` must be the hub whose link `i` is device `i`'s link.
pub fn run<L: BlockingLink>(
    mv: &TriggeredMove,
    devs: &mut [Device<L>],
    hub: Option<&Hub>,
) -> Result<TriggeredReport, HostError>
where
    L::Error: std::fmt::Debug,
{
    run_with_idle(mv, devs, hub, &mut |_| Ok(()))
}

/// A hook the wait for a triggered move calls on every pass (about every
/// 0.5 ms) with the devices; an error ends the move like any other error
/// (the group is stopped). It should not block: while it runs, the wait
/// neither pumps events nor sends the host lifelines. A hook may block
/// briefly only when the move's stop is local (the trigger armed on the
/// device that drives every motor of the move, so no host relay or
/// keepalive of the move waits on it), and only for a bounded time: the
/// machine's SG_RESULT sampler (`kiseki-machine` `SgSampler`) makes up
/// to two blocking register reads per pass under that rule, and stops
/// after the first failed one, so the longest lifeline gap it adds is one
/// client timeout (500 ms) plus a round trip, on top of
/// [`crate::HOST_ALIVE_INTERVAL`]: under the 1 s minimum host-loss
/// timeout (`HOST_TIMEOUT_MIN_MS`).
pub type IdleHook<'a, L> = dyn FnMut(&mut [Device<L>]) -> Result<(), String> + 'a;

/// [`run`] with an idle hook (the machine's periodic host tasks).
pub fn run_with_idle<L: BlockingLink>(
    mv: &TriggeredMove,
    devs: &mut [Device<L>],
    hub: Option<&Hub>,
    idle: &mut IdleHook<'_, L>,
) -> Result<TriggeredReport, HostError>
where
    L::Error: std::fmt::Debug,
{
    let sensor = mv.trigger.device;
    if sensor >= devs.len() || mv.motors.iter().any(|m| m.device >= devs.len()) {
        return Err(HostError::Invalid("device index out of range".into()));
    }
    if mv.motors.is_empty() {
        return Err(HostError::Invalid("no motors".into()));
    }
    let mut motor_devs: Vec<usize> = mv.motors.iter().map(|m| m.device).collect();
    motor_devs.sort_unstable();
    motor_devs.dedup();
    let remote: Vec<usize> = motor_devs
        .iter()
        .copied()
        .filter(|&d| d != sensor)
        .collect();
    if !remote.is_empty() && hub.is_none() {
        return Err(HostError::Invalid(
            "group spans devices: the relay hub is required".into(),
        ));
    }
    // Recovery: an arming still held by a member device is a leftover of
    // an earlier move whose disarm was lost (runs are serialised over the
    // devices, so nothing else can own it). Disarm it; the device stays
    // strict and would otherwise refuse the new arming.
    let mut recovered = Vec::new();
    {
        let mut all = motor_devs.clone();
        if !all.contains(&sensor) {
            all.push(sensor);
        }
        // Clock check first: a refusal must leave the devices untouched.
        ensure_clocks(mv.clock, devs, &all)?;
        for &d in &all {
            let l = devs[d].client.request::<GroupListEp>(&())?;
            for g in l.armings.into_iter().flatten() {
                devs[d].client.request::<GroupDisarmEp>(&g)?;
                recovered.push((d, g));
            }
        }
    }
    // Mirrors from the current positions.
    let mut members = Vec::new();
    for m in &mv.motors {
        let d = &mut devs[m.device];
        if m.segments.is_empty() || m.segments.len() > usize::from(d.info.caps.queue_depth) {
            return Err(HostError::Invalid(format!(
                "motor {}/{}: {} segments, need 1..={} (queued up front)",
                m.device,
                m.motor,
                m.segments.len(),
                d.info.caps.queue_depth
            )));
        }
        let p = d
            .client
            .request::<Position>(&GetPosition { motor: m.motor })?
            .map_err(|e| HostError::Invalid(format!("{e:?}")))?;
        if p.moving {
            return Err(HostError::Invalid(format!(
                "motor {}/{} is moving",
                m.device, m.motor
            )));
        }
        let mut mirror = Mirror::new(p.position);
        for w in &m.segments {
            mirror.push(w)?;
        }
        members.push(Member {
            device: m.device,
            motor: m.motor,
            mirror,
            start_tick: 0,
            start_ext: 0,
            start_position: p.position,
            start_stream_ticks: p.stream_ticks,
            started: false,
        });
    }
    // The sensor device first: the disarm goes out in this order (see
    // `Guard::disarm`).
    let mut involved = vec![sensor];
    involved.extend(motor_devs.iter().copied().filter(|&d| d != sensor));
    if !remote.is_empty() {
        mv.keepalive.validate()?;
    }
    ensure_clocks(mv.clock, devs, &involved)?;
    mv.aborted()?;
    let mut guard = Guard {
        devs,
        group: mv.group,
        motor_devs: motor_devs.clone(),
        involved: involved.clone(),
        hub,
        armed: true,
        last_alive: None,
    };
    let res = arm_and_move(
        mv,
        guard.devs,
        hub,
        &mut members,
        &motor_devs,
        &remote,
        idle,
    );
    // The wait loop's last lifelines; after an error, none known (the
    // disarm's lifelines go out at once).
    guard.last_alive = res.as_ref().ok().and_then(|w| w.last_alive);
    if res.as_ref().map_or(true, |w| w.timed_out) {
        // Never leave a started move running: stop before disarming. Also
        // at the hard deadline with members still moving, so their stop
        // does not wait behind the sensor device's disarm (sent first). The
        // stop is queued without waiting on any link, so a trigger's
        // relayed stop still reaches each motor device before its disarm.
        guard.stop_members();
    }
    // No trigger: does the sensor device still hold the arming? A halt or
    // reset disarms it, and its motors (if any) need not have stopped
    // early (K-355). Asked before the disarm, which would drop it anyway; a
    // trigger after this look still shows in the disarm ack. Lifelines to
    // every device first and a short timeout: a silent sensor device must
    // not hold up the disarm by a full client timeout on top of the
    // disarm's own. A reply that misses the timeout still comes in front of
    // the disarm ack on the sensor's link and is taken from the events
    // after the disarm: a slow link is not a silent device.
    let mut list = ListAsk::NotAsked;
    if let Ok(w) = &res
        && !w.already
        && w.triggered.is_none()
        && w.fault.is_none()
    {
        guard.lifelines();
        let d = &mut guard.devs[sensor];
        let rtt = d.clock.recent_rtt().unwrap_or_default();
        let within = rtt
            .saturating_mul(GROUP_LIST_TIMEOUT_RTTS)
            .max(GROUP_LIST_TIMEOUT)
            .min(d.client.timeout);
        list = match d.client.request_within::<GroupListEp>(&(), within) {
            Ok((_, Ok(l))) => ListAsk::Answered(l),
            Ok((seq, Err(_))) => ListAsk::Late(seq),
            Err(_) => ListAsk::Unanswered,
        };
    }
    let acks = guard.disarm();
    // Every blocking request from here on goes through the same lifeline
    // gate, so the bound holds to the end of `run`.
    let mut life = guard.last_alive;
    let devs = &mut *guard.devs;
    if let ListAsk::Late(seq) = list {
        list = match devs[sensor].client.take_response::<GroupListEp>(seq) {
            Some(Ok(l)) => ListAsk::Answered(l),
            _ => ListAsk::Unanswered,
        };
    }
    let mut lost_arming = Vec::new();
    if let ListAsk::Answered(l) = &list
        && !l.armings.contains(&Some(mv.group))
    {
        lost_arming.push(sensor);
    }
    let wait = res?;
    let wait_timed_out = wait.timed_out;
    // A device that does not answer the disarm (it vanished) is reported;
    // the motor devices' own state decides the outcome.
    let mut acked = Vec::new();
    let mut unreachable = Vec::new();
    // The first motor device that did not answer: the read-back would only
    // time out on it again (a second client timeout in a row), so `run`
    // ends with its error instead.
    let mut member_lost = None;
    for (d, a) in acks {
        match a {
            Ok(a) => acked.push((d, a)),
            // Silent (timeout) or gone (link error: unplugged, port closed).
            Err(e @ (HostError::Timeout(_) | HostError::Link(_))) => {
                unreachable.push(d);
                if motor_devs.contains(&d) && member_lost.is_none() {
                    member_lost = Some(e);
                }
            }
            Err(e) => return Err(e),
        }
    }
    if let Some(e) = member_lost {
        return Err(e);
    }
    if wait.already {
        // Refused at arm: nothing was started.
        let motors = read_back(devs, &members, None, &[], &mut life)?;
        return Ok(TriggeredReport {
            outcome: Outcome::AlreadyTriggered,
            trigger_tick: None,
            motors,
            stops: Vec::new(),
            unreachable,
            recovered,
            lost_arming,
            unanswered: Vec::new(),
            reference_uncertainty: None,
            late_steps: None,
            step_lags: Vec::new(),
        });
    }
    if !remote.is_empty() && mv.clock.post_samples > 0 {
        for &d in &involved {
            if !unreachable.contains(&d) {
                lifelines(devs, &mut life);
                devs[d].sync_clock(mv.clock.post_samples.max(2), Duration::from_millis(2))?;
            }
        }
    }
    let trigger_tick = acked
        .iter()
        .find(|(d, _)| *d == sensor)
        .and_then(|(_, a)| a.triggered)
        .or(wait.triggered);
    // The trigger instant on the host time line (sensor clock model).
    let trig_host = trigger_tick.map(|t| {
        let c = &devs[sensor].clock;
        c.instant_at(c.extend_near(t, c.host_clock().now()) as f64)
    });
    let to_device = |d: usize, devs: &[Device<L>]| -> Option<f64> {
        let t = trigger_tick?;
        if d == sensor {
            let c = &devs[sensor].clock;
            Some(c.extend_near(t, c.host_clock().now()) as f64)
        } else {
            Some(devs[d].clock.tick_at_f64(trig_host?))
        }
    };
    let reference_uncertainty = trig_host.map(|at| {
        if remote.is_empty() {
            return Duration::ZERO;
        }
        let worst = remote
            .iter()
            .map(|&d| devs[d].clock.uncertainty(at))
            .max()
            .unwrap_or(Duration::ZERO);
        devs[sensor].clock.uncertainty(at).saturating_add(worst)
    });
    let mut stops = Vec::new();
    for (d, a) in &acked {
        let Some((tick, cause)) = a.stopped else {
            continue;
        };
        let latency = to_device(*d, devs).map(|tt| {
            let c = &devs[*d].clock;
            (c.extend_near(tick, c.host_clock().now()) as f64 - tt) / c.rate.max(1.0)
        });
        stops.push(DeviceStop {
            device: *d,
            tick,
            cause,
            latency,
        });
    }
    let conv: Vec<Option<f64>> = members.iter().map(|m| to_device(m.device, devs)).collect();
    let mut motors = read_back(devs, &members, Some(&conv), &stops, &mut life)?;
    for (r, m) in motors.iter_mut().zip(&members) {
        r.overshoot = r.at_trigger.map(|p| r.final_position - p);
        r.at_trigger_uncertainty = reference_uncertainty.and_then(|u| {
            if r.final_stream_ticks == 0 {
                // Never moved: its position at the trigger is exact.
                return Some(0.0);
            }
            let speed = speed_at(m, r.trigger_tick?, &devs[m.device])?;
            Some(u.as_secs_f64() * speed)
        });
    }
    let fault = wait.fault.or_else(|| {
        // A keepalive loss seen only in the disarm ack (fault event lost).
        stops
            .iter()
            .any(|s| s.cause == StopCause::KeepaliveLost)
            .then(|| Fault {
                source: FaultSource::Group(mv.group.group),
                code: FaultCode::KeepaliveLost,
                severity: Severity::StopMotion,
                tick: 0,
                detail: u32::from(mv.group.seq),
            })
    });
    // Every motor device must have stopped the group by a real stop (not by
    // the disarm) once the trigger fired.
    let unconfirmed: Vec<usize> = motor_devs
        .iter()
        .copied()
        .filter(|d| {
            !stops
                .iter()
                .any(|s| s.device == *d && s.cause != StopCause::Disarm)
        })
        .collect();
    // The trigger fired after the arm but before any member ran a sample
    // of its stream (a member device refused its start because the stop
    // was already in, or stopped it before its start tick): nothing moved,
    // the same for the caller as a condition that held at arm time
    // (K-798). The report keeps the trigger tick, which tells the two
    // apart. Some members ran while others never did is an error
    // (`read_back`).
    let nothing_moved = motors.iter().all(|r| r.final_stream_ticks == 0);
    let outcome = match (fault, trigger_tick) {
        (Some(f), _) => Outcome::Fault(f),
        (None, Some(_)) if !unconfirmed.is_empty() => Outcome::StopUnconfirmed(unconfirmed),
        (None, Some(_)) if nothing_moved => Outcome::AlreadyTriggered,
        (None, Some(_)) => Outcome::Triggered,
        (None, None) if wait_timed_out => Outcome::StoppedAtDeadline,
        (None, None) => Outcome::NotTriggered,
    };
    let reference = outcome != Outcome::AlreadyTriggered;
    let late_steps = trigger_tick.filter(|_| reference).and_then(|_| {
        // A sampled sensor's trigger tick is a sample's tick, shifted by
        // the lag at the motion tick that saw it.
        let eddy = matches!(
            mv.trigger.condition,
            TriggerCondition::EddyProbe { .. }
                | TriggerCondition::EddyContact { .. }
                | TriggerCondition::LoadCell { .. }
        );
        // The sensor's own device counts too when other devices carry
        // motors: its stamp is shifted by its own lag, and the on-time
        // devices' positions are read at that shifted tick.
        late_steps(devs, &acked, &motor_devs, |d| {
            d != sensor || eddy || !remote.is_empty()
        })
    });
    let step_lags = acked
        .iter()
        .filter(|(d, a)| motor_devs.contains(d) && a.max_lag > 0)
        .map(|&(d, a)| {
            let rate = devs[d].clock.rate.max(1.0);
            (d, Duration::from_secs_f64(f64::from(a.max_lag) / rate))
        })
        .collect();
    // A sensor device that did not answer after a wait with no trigger:
    // "did not trigger" is not known (K-355).
    let unanswered = if outcome == Outcome::NotTriggered
        && matches!(list, ListAsk::Unanswered)
        && unreachable.contains(&sensor)
    {
        vec![sensor]
    } else {
        Vec::new()
    };
    Ok(TriggeredReport {
        outcome,
        trigger_tick,
        motors,
        stops,
        unreachable,
        recovered,
        lost_arming,
        unanswered,
        reference_uncertainty,
        late_steps,
        step_lags,
    })
}

/// The worst motor device (of `motor_devs`, where `counts`) whose disarm
/// reported a step lag past [`LATE_STEPS_MOTION_TICKS`] of its motion
/// ticks.
fn late_steps<L>(
    devs: &[Device<L>],
    acked: &[(usize, DisarmAck)],
    motor_devs: &[usize],
    counts: impl Fn(usize) -> bool,
) -> Option<LateSteps> {
    let secs = |d: &Device<L>, ticks: u32| {
        Duration::from_secs_f64(f64::from(ticks) / d.clock.rate.max(1.0))
    };
    acked
        .iter()
        .filter(|(d, _)| motor_devs.contains(d) && counts(*d))
        .filter_map(|&(d, a)| {
            let dev = &devs[d];
            let limit = dev
                .info
                .caps
                .motion_tick_ticks
                .max(1)
                .saturating_mul(LATE_STEPS_MOTION_TICKS);
            (a.max_lag > limit).then(|| LateSteps {
                device: d,
                lag: secs(dev, a.max_lag),
                limit: secs(dev, limit),
            })
        })
        .max_by_key(|l| l.lag)
}

/// Speed of member `m` at extended device tick `t`, microsteps per second.
fn speed_at<L>(m: &Member, t: f64, d: &Device<L>) -> Option<f64> {
    let mt = f64::from(d.info.caps.motion_tick_ticks.max(1));
    let start = m.start_ext as f64;
    if t < start {
        return Some(0.0);
    }
    let n = ((t - start) / mt).floor() as u64;
    let a = m.mirror.position_at(n.min(m.mirror.total_ticks()))?;
    let b = m.mirror.position_at((n + 1).min(m.mirror.total_ticks()))?;
    let per_tick = (b - a) as f64 / kiseki_motion_eval::ONE as f64;
    Some(per_tick.abs() * d.clock.rate.max(1.0) / mt)
}

/// Re-sync clock models that are too old or too poor; refuse if they stay
/// poor.
pub fn ensure_clocks<L: BlockingLink>(
    p: ClockPolicy,
    devs: &mut [Device<L>],
    involved: &[usize],
) -> Result<(), HostError>
where
    L::Error: std::fmt::Debug,
{
    for &d in involved {
        let mut tries = 0;
        loop {
            let c = &devs[d].clock;
            let now = c.host_clock().now();
            let u = c.uncertainty(now);
            let limit = devs[d].max_uncertainty.unwrap_or(p.max_uncertainty);
            if c.age(now) <= p.max_age && u <= limit {
                break;
            }
            if tries >= p.attempts {
                return Err(HostError::ClockQuality {
                    device: d,
                    uncertainty: u,
                });
            }
            tries += 1;
            devs[d].sync_clock(p.resync_samples.max(2), Duration::from_millis(2))?;
        }
    }
    Ok(())
}

/// Fire-and-forget `kiseki/host/alive` to every device before a blocking
/// request of [`run`] after the wait (the group list, each disarm, each
/// clock sync, each read-back), once the last ones (`last`: the wait
/// loop's or these) are [`crate::HOST_ALIVE_INTERVAL`] old, and always
/// when none is known (after a failed wait). Only the list and the
/// disarms can time out without ending `run`, and each is preceded by this
/// gate; so a device hears from the host at least every interval plus one
/// client timeout and a few round trips, however many devices stop
/// answering (the idle hook's bound, [`IdleHook`]). On a healthy path
/// these requests take a few round trips and add no message.
fn lifelines<L: BlockingLink>(devs: &mut [Device<L>], last: &mut Option<Instant>)
where
    L::Error: std::fmt::Debug,
{
    let Some(clk) = devs.first().map(|d| d.client.clock().clone()) else {
        return;
    };
    if last.is_some_and(|t| clk.elapsed(t) < crate::HOST_ALIVE_INTERVAL) {
        return;
    }
    for d in devs.iter_mut() {
        let _ = d.client.send_alive();
    }
    *last = Some(clk.now());
}

/// What the sensor device's group list after a wait with no trigger gave.
enum ListAsk {
    /// Not asked (a trigger, a fault, a refused arm, an error).
    NotAsked,
    /// The reply.
    Answered(GroupList),
    /// No reply within the short timeout yet (request sequence number).
    Late(u8),
    /// No reply up to the disarm ack, or the request could not be sent.
    Unanswered,
}

/// Stops and disarms the group on every involved device when `run` leaves
/// early (error or panic). The normal path disarms explicitly.
struct Guard<'a, L: BlockingLink>
where
    L::Error: std::fmt::Debug,
{
    devs: &'a mut [Device<L>],
    group: GroupRef,
    motor_devs: Vec<usize>,
    involved: Vec<usize>,
    hub: Option<&'a Hub>,
    armed: bool,
    /// When the last lifelines went to every device (the wait loop's or
    /// [`Guard::lifelines`]'); `None` before the wait loop sent any.
    last_alive: Option<Instant>,
}

impl<L: BlockingLink> Guard<'_, L>
where
    L::Error: std::fmt::Debug,
{
    /// Best-effort stop to every motor device. With a hub the stop is
    /// queued on every motor link's priority path first (no waiting on any
    /// link, so a stalled link cannot delay the others); the client sends
    /// follow only as a fallback (or without a hub).
    fn stop_members(&mut self) {
        if let Some(h) = self.hub
            && h.post_stop(self.group, &self.motor_devs).is_ok()
        {
            return;
        }
        for &d in &self.motor_devs {
            let _ = self.devs[d]
                .client
                .send_topic::<GroupStopTopic>(&self.group);
        }
    }

    /// [`lifelines`] with the guard's state.
    fn lifelines(&mut self) {
        lifelines(self.devs, &mut self.last_alive);
    }

    /// Disarm every involved device (a device-side disarm also stops member
    /// motors that still move) and remove the route.
    ///
    /// In `involved` order, the sensor device first (ksk-38qu): once its
    /// disarm is acknowledged no trigger can fire any more, and a trigger
    /// that fired before it is in front of the ack on the sensor's link, so
    /// the relay has already queued its stop on every motor link (the
    /// reader posts the stop before it hands the message on, and a client
    /// send writes the queued priority messages first). Each motor device
    /// therefore sees the stop before its own disarm and records a real
    /// stop, also when its motors had finished (a probe at rest crossing
    /// its threshold after the wait loop ended). Motor devices first left
    /// a gap in which such a stop met a device with no arming
    /// ([`Outcome::StopUnconfirmed`]).
    ///
    /// Lifelines to every device before each request: a device that does
    /// not answer costs one client timeout, and two of them in a row (the
    /// sensor device and a motor device) would otherwise leave every other
    /// device without a host message past the 1 s minimum host-loss timeout.
    fn disarm(&mut self) -> Vec<(usize, Result<DisarmAck, HostError>)> {
        self.armed = false;
        let mut acks = Vec::new();
        for i in 0..self.involved.len() {
            let d = self.involved[i];
            self.lifelines();
            acks.push((d, self.devs[d].client.request::<GroupDisarmEp>(&self.group)));
        }
        if let Some(h) = self.hub {
            h.remove(self.group);
        }
        acks
    }
}

impl<L: BlockingLink> Drop for Guard<'_, L>
where
    L::Error: std::fmt::Debug,
{
    fn drop(&mut self) {
        if self.armed {
            self.stop_members();
            let _ = self.disarm();
        }
    }
}

#[derive(Default)]
struct Wait {
    already: bool,
    triggered: Option<Tick>,
    fault: Option<Fault>,
    /// Members were still moving at the hard deadline.
    timed_out: bool,
    /// When the wait loop last sent lifelines to every device.
    last_alive: Option<Instant>,
}

fn arm_and_move<L: BlockingLink>(
    mv: &TriggeredMove,
    devs: &mut [Device<L>],
    hub: Option<&Hub>,
    members: &mut [Member],
    motor_devs: &[usize],
    remote: &[usize],
    idle: &mut IdleHook<'_, L>,
) -> Result<Wait, HostError>
where
    L::Error: std::fmt::Debug,
{
    let sensor = mv.trigger.device;
    let ticks = |d: &Device<L>, t: Duration| -> u32 {
        (t.as_secs_f64() * d.clock.rate.max(1.0))
            .ceil()
            .min(f64::from(u32::MAX)) as u32
    };
    // 1. Join motor devices (keepalive only where the trigger is remote).
    for &d in motor_devs {
        let mask = mv
            .motors
            .iter()
            .filter(|m| m.device == d)
            .fold(0u8, |a, m| a | (1u8 << (m.motor & 7)));
        if mv.motors.iter().any(|m| m.device == d && m.motor >= 8) {
            return Err(HostError::Invalid("motor index >= 8 in a group".into()));
        }
        let keepalive_ticks = if d == sensor {
            0
        } else {
            ticks(&devs[d], mv.keepalive.timeout)
        };
        devs[d]
            .client
            .request::<GroupJoinEp>(&GroupJoin {
                group: mv.group,
                motors: mask,
                keepalive_ticks,
            })?
            .map_err(HostError::Group)?;
    }
    // 2. Relay table before the trigger can fire.
    if let Some(h) = hub
        && !remote.is_empty()
    {
        h.install(Route::new(sensor, mv.group, remote.to_vec())?);
    }
    // 3. Arm.
    let alive_ticks = if remote.is_empty() {
        0
    } else {
        ticks(&devs[sensor], mv.keepalive.interval).max(1)
    };
    let arm = devs[sensor].client.request::<TriggerArmEp>(&TriggerArm {
        group: mv.group,
        condition: mv.trigger.condition,
        alive_ticks,
    })?;
    match arm {
        Ok(_) => {}
        Err(GroupError::AlreadyTriggered) => {
            return Ok(Wait {
                already: true,
                ..Wait::default()
            });
        }
        Err(e) => return Err(HostError::Group(e)),
    }
    // 3b. A remote motor device refuses stream starts until its first
    // keepalive; the relay forwards it on the same link before our start.
    if let Some(h) = hub
        && !remote.is_empty()
    {
        let clk = h.clock();
        let until = clk.now() + mv.keepalive.timeout.max(Duration::from_millis(20)) * 4;
        loop {
            let st = h.route_status(mv.group);
            if st.is_some_and(|s| s.alive_forwarded > 0 || s.fired.is_some()) {
                break;
            }
            mv.aborted()?;
            if clk.now() >= until {
                return Err(HostError::Timeout("first relayed keepalive"));
            }
            clk.sleep(Duration::from_micros(200));
        }
    }
    // 4. Queue the whole move on every member, same host start instant.
    let clk = devs
        .get(sensor)
        .map(|d| d.client.clock().clone())
        .unwrap_or_default();
    // The segment requests go one after the other, each waiting for its
    // reply: at least a round trip each (ksk-6kxy).
    let need = mv
        .motors
        .iter()
        .fold(Duration::from_millis(20), |acc, spec| {
            let rtt = devs[spec.device].clock.recent_rtt().unwrap_or_default();
            acc.saturating_add(rtt.saturating_mul(3 * spec.segments.len() as u32))
        });
    let start_at = clk.now() + mv.lead.max(need);
    let mut end_at = start_at;
    for (m, spec) in members.iter_mut().zip(&mv.motors) {
        mv.aborted()?;
        let d = &mut devs[m.device];
        m.start_ext = d.clock.tick_at(start_at);
        m.start_tick = m.start_ext as u32;
        let mt = f64::from(d.info.caps.motion_tick_ticks.max(1));
        let dur = m.mirror.total_ticks() as f64 * mt / d.clock.rate.max(1.0);
        end_at = end_at.max(start_at + Duration::from_secs_f64(dur));
        let (first, rest) = spec
            .segments
            .split_first()
            .ok_or_else(|| HostError::Invalid("empty stream".into()))?;
        let r = d.client.request::<StartStream>(&StreamStart {
            motor: m.motor,
            seq: 0,
            start: m.start_tick,
            end: rest.is_empty(),
            segment: *first,
        })?;
        if !queued(r, &d.client, mv.group)? {
            continue;
        }
        m.started = true;
        for (i, w) in rest.iter().enumerate() {
            let body = EnqueueSegment {
                motor: m.motor,
                seq: (i + 1) as u8,
                segment: *w,
            };
            let r = if i + 1 == rest.len() {
                d.client.request::<EnqueueEnd>(&body)?
            } else {
                d.client.request::<Enqueue>(&body)?
            };
            if !queued(r, &d.client, mv.group)? {
                break;
            }
        }
    }
    // 5. Wait for the trigger and every stop, or the end of travel.
    let mut w = Wait::default();
    let mut stopped: Vec<usize> = Vec::new();
    let deadline = end_at + mv.settle;
    let hard_deadline = deadline + Duration::from_secs(2);
    let mut last_alive = clk.now();
    // Counted from here as the loop counts it (the setup's requests just
    // went out).
    w.last_alive = Some(last_alive);
    loop {
        // Abort (Ctrl-C, SIGTERM): the caller stops the members and
        // disarms (the guard path), right away.
        mv.aborted()?;
        if clk.elapsed(last_alive) >= crate::HOST_ALIVE_INTERVAL {
            // Every device, also those not in this move, must keep hearing
            // from the host or its host-loss timeout expires during a long
            // triggered move. Fire and forget (the reply becomes an ignored
            // event): a device that stopped answering must not delay or
            // abort the wait, its loss is handled by the keepalive.
            for d in devs.iter_mut() {
                let _ = d.client.send_alive();
            }
            last_alive = clk.now();
            w.last_alive = Some(last_alive);
        }
        idle(devs).map_err(HostError::Invalid)?;
        for &d in motor_devs.iter().chain(std::iter::once(&sensor)) {
            devs[d].client.pump(Duration::from_micros(500))?;
            for ev in devs[d].client.drain_events() {
                match ev {
                    Event::Triggered(t) if t.group == mv.group && d == sensor => {
                        w.triggered.get_or_insert(t.tick);
                    }
                    Event::GroupStopped(s) if s.group == mv.group => {
                        if !stopped.contains(&d) {
                            stopped.push(d);
                        }
                    }
                    Event::Fault(f) => {
                        w.fault.get_or_insert(f);
                    }
                    _ => {}
                }
            }
        }
        if w.fault.is_some() {
            break;
        }
        let all_stopped = motor_devs.iter().all(|d| stopped.contains(d));
        if w.triggered.is_some() && all_stopped {
            break;
        }
        let now = clk.now();
        if now >= deadline {
            // Planned end passed: done once no member still moves (clock
            // estimates may be slightly off), or at the hard deadline.
            let mut moving = false;
            for m in members.iter() {
                let p = devs[m.device]
                    .client
                    .request::<Position>(&GetPosition { motor: m.motor })?
                    .map_err(|e| HostError::Invalid(format!("{e:?}")))?;
                moving |= p.moving;
            }
            if !moving || now >= hard_deadline {
                w.timed_out = moving;
                break;
            }
        }
    }
    Ok(w)
}

/// Whether a queue request was accepted. `GroupStopped` ends the queuing
/// for that motor only if the device did report the stop of this arming
/// (its `group/stopped` precedes the reply on the link); anything else,
/// including `BadStart` (a busy motor), is an error.
fn queued<L: BlockingLink>(
    r: EnqueueResult,
    c: &Client<L>,
    group: GroupRef,
) -> Result<bool, HostError>
where
    L::Error: std::fmt::Debug,
{
    match r {
        Ok(_) => Ok(true),
        Err(EnqueueError::GroupStopped)
            if c.peek_events()
                .any(|e| matches!(e, Event::GroupStopped(s) if s.group == group)) =>
        {
            Ok(false)
        }
        Err(e) => Err(HostError::Enqueue(e)),
    }
}

/// Check a member's read-back against its mirror: `Ok(true)` when the
/// device ran the move's stream (its position is the mirror's after the
/// samples it ran), `Ok(false)` when it never ran it. Anything else is a
/// mismatch.
///
/// Never run means refused (`started` false: the device's group was
/// already stopped), or accepted and dropped by a stop before the motion
/// context took it up. The device then still reports its previous
/// stream's sample count, at the start position. The second case is
/// accepted only with `stopped_before_start` (the device recorded a real
/// stop of this arming at or before the member's start tick): without that
/// evidence an unchanged count at the start is read against the mirror as
/// always, so a device that ran a stream as long as the previous one
/// without moving is still a mismatch (K-798).
fn check_member(
    m: &Member,
    p: &PositionReport,
    stopped_before_start: bool,
) -> Result<bool, HostError> {
    let unrun = p.position == m.start_position && p.stream_ticks == m.start_stream_ticks;
    if m.started {
        if stopped_before_start && unrun {
            return Ok(false);
        }
        match m.mirror.position_at(u64::from(p.stream_ticks)) {
            Some(mirror) if mirror == p.position => return Ok(true),
            Some(mirror) => {
                return Err(HostError::PositionMismatch {
                    device: p.position,
                    mirror,
                    stream_ticks: p.stream_ticks,
                });
            }
            None => return Err(HostError::Invalid("device ran past the mirror".into())),
        }
    }
    if p.position != m.start_position {
        return Err(HostError::PositionMismatch {
            device: p.position,
            mirror: m.start_position,
            stream_ticks: p.stream_ticks,
        });
    }
    Ok(false)
}

fn read_back<L: BlockingLink>(
    devs: &mut [Device<L>],
    members: &[Member],
    conv: Option<&[Option<f64>]>,
    stops: &[DeviceStop],
    life: &mut Option<Instant>,
) -> Result<Vec<MotorResult>, HostError>
where
    L::Error: std::fmt::Debug,
{
    let mut out = Vec::new();
    let mut unrun = None;
    for (i, m) in members.iter().enumerate() {
        lifelines(devs, life);
        let d = &mut devs[m.device];
        let p = d
            .client
            .request::<Position>(&GetPosition { motor: m.motor })?
            .map_err(|e| HostError::Invalid(format!("{e:?}")))?;
        // A member whose stream never ran (nothing started when the
        // condition held at arm time, or the stop came before its start)
        // must be where it was; the device's sample count is its previous
        // stream's (K-798).
        // The stop is recent (extended near now); the start is the
        // extended tick from queue time, so a move longer than half the
        // tick wrap compares right.
        let now = d.clock.host_clock().now();
        let stopped_before_start = stops.iter().any(|s| {
            s.device == m.device
                && s.cause != StopCause::Disarm
                && d.clock.extend_near(s.tick, now) <= m.start_ext
        });
        let ran = check_member(m, &p, stopped_before_start)?;
        // Stopped at or before its start tick, a member would not have
        // moved even if it had run: only one that should have is out of
        // step with the others.
        if !ran && !stopped_before_start {
            unrun.get_or_insert(i);
        }
        let trigger_tick = conv.and_then(|c| c.get(i).copied().flatten());
        let at_trigger = trigger_tick.map(|t| {
            // No sample ran: the motor was at its start when the trigger
            // fired (the stop follows the trigger), whatever the clock
            // conversion says.
            if !ran || p.stream_ticks == 0 {
                return m.start_position;
            }
            // Samples run at start + k * mt (k = 0, 1, ..); the position at
            // tick t is the one after every sample at or before t.
            let mt = f64::from(d.info.caps.motion_tick_ticks.max(1));
            let start = m.start_ext as f64;
            let n = if t < start {
                0
            } else {
                (((t - start) / mt).floor() as u64 + 1).min(m.mirror.total_ticks())
            };
            m.mirror.position_at(n).unwrap_or(m.start_position)
        });
        out.push(MotorResult {
            device: m.device,
            motor: m.motor,
            start_tick: m.start_tick,
            start_tick_ext: m.start_ext,
            start_position: m.start_position,
            planned_end: m.mirror.end_position(),
            trigger_tick,
            at_trigger,
            final_position: p.position,
            final_stream_ticks: if ran { p.stream_ticks } else { 0 },
            overshoot: None,
            at_trigger_uncertainty: None,
        });
    }
    // A member that never ran its stream, though its device's stop came
    // after its start tick, while another ran samples: the motors did not
    // move together (its start reached the device after the stop, past the
    // start tick), so the motion was not the planned one and no position
    // from it is a measurement. Where every member that never ran was
    // stopped before its start, the others' samples are the usual spread
    // of stop latencies over devices: a normal trigger.
    if let Some(i) = unrun
        && let Some(r) = out.iter().find(|r| r.final_stream_ticks > 0)
    {
        let u = &out[i];
        return Err(HostError::Invalid(format!(
            "the move's motors did not start together: motor {}/{} ran {} samples, motor {}/{} never ran its stream (refused or dropped after the stop)",
            r.device, r.motor, r.final_stream_ticks, u.device, u.motor
        )));
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::motion::segment_from_poly;
    use kiseki_motion_eval::ONE;

    /// A member at `start` whose previous stream ran `prev` samples, with
    /// a 100-sample stream of 1 microstep per sample.
    fn member(start: RawPosition, prev: u32, started: bool) -> Member {
        let mut mirror = Mirror::new(start);
        mirror.push(&segment_from_poly(1.0, 0.0, 0.0, 100)).unwrap();
        Member {
            device: 0,
            motor: 0,
            mirror,
            start_tick: 0,
            start_ext: 0,
            start_position: start,
            start_stream_ticks: prev,
            started,
        }
    }

    fn report(position: RawPosition, stream_ticks: u32) -> PositionReport {
        PositionReport {
            motor: 0,
            tick: 0,
            stream_ticks,
            last_completed_seq: None,
            position,
            moving: false,
            enabled: true,
        }
    }

    const START: RawPosition = -5000 * ONE as RawPosition;

    #[test]
    fn a_member_that_ran_its_stream_is_checked_against_the_mirror() {
        let m = member(START, 14241, true);
        let at = m.mirror.position_at(40).unwrap();
        assert!(check_member(&m, &report(at, 40), false).unwrap());
        // No sample run yet (stopped before its start tick).
        assert!(check_member(&m, &report(START, 0), false).unwrap());
        assert!(check_member(&m, &report(START, 0), true).unwrap());
        let e = check_member(&m, &report(at + 1, 40), false).unwrap_err();
        assert!(matches!(e, HostError::PositionMismatch { .. }), "{e:?}");
    }

    /// K-798: a start the device refused (the stop was already in) leaves
    /// the previous stream's sample count, which the new mirror must not
    /// be read at.
    #[test]
    fn a_refused_start_is_checked_against_the_start_position() {
        let m = member(START, 14241, false);
        assert!(!check_member(&m, &report(START, 14241), false).unwrap());
        let e = check_member(&m, &report(START + ONE as RawPosition, 14241), false).unwrap_err();
        assert!(
            matches!(e, HostError::PositionMismatch { mirror, .. } if mirror == START),
            "{e:?}"
        );
    }

    /// An accepted start that a stop dropped before the motion context took
    /// it up: the device still reports the previous stream at the start.
    /// Accepted as not run only when the device stopped at or before the
    /// start tick.
    #[test]
    fn an_accepted_start_dropped_unrun_counts_as_not_run() {
        let m = member(START, 14241, true);
        assert!(!check_member(&m, &report(START, 14241), true).unwrap());
        // Previous count 60, within the new mirror (which is past the start
        // there): still not run, not a mismatch.
        let m = member(START, 60, true);
        assert!(!check_member(&m, &report(START, 60), true).unwrap());
        // Without the stop before the start it is read against the mirror.
        let e = check_member(&m, &report(START, 60), false).unwrap_err();
        assert!(matches!(e, HostError::PositionMismatch { .. }), "{e:?}");
        // Moved away from the start with the old count: a mismatch.
        let e = check_member(&m, &report(START - ONE as RawPosition, 60), true).unwrap_err();
        assert!(matches!(e, HostError::PositionMismatch { .. }), "{e:?}");
    }

    /// Review finding: a device that ran a stream as long as the previous
    /// one but stayed at the start (its position did not follow) is a
    /// mismatch, not "never ran", when nothing stopped it before its start.
    #[test]
    fn an_equal_length_stream_run_in_place_is_a_mismatch() {
        let m = member(START, 100, true);
        let e = check_member(&m, &report(START, 100), false).unwrap_err();
        assert!(
            matches!(
                e,
                HostError::PositionMismatch {
                    stream_ticks: 100,
                    ..
                }
            ),
            "{e:?}"
        );
        // With a stop before the start it is the dropped start.
        assert!(!check_member(&m, &report(START, 100), true).unwrap());
    }
}
