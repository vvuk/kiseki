// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host-loss safety on the split contexts (`ctx::split` -> [`MotionCtx`] /
//! [`LinkCtx`]), stepped in the firmware's order: the watchdog lives in H
//! (a chore of [`MotionCtx::tick`]), the halt and release travel to M as
//! stop words, and L publishes the fault. These moved off the step-2
//! `Device` wrapper (audit finding 14) so the safety result holds on the
//! code the firmware actually runs.

extern crate std;
use super::*;
use std::boxed::Box;
use std::vec::Vec;

const BUF: usize = 255;

type MC<'a> = MotionCtx<'a, 2, 16, 4>;
type LC<'a> = LinkCtx<'a, 2, 16, 4>;
/// A device's split storage: its `Shared` and M's core.
struct Sh {
    s: Shared<2, 16>,
    c: core::mem::MaybeUninit<MotionStore<2, 16, 4>>,
}

impl Default for Sh {
    fn default() -> Self {
        Self {
            s: Shared::new(),
            c: core::mem::MaybeUninit::uninit(),
        }
    }
}

/// A `Hal` with one heater; `shorted` makes its sensor read 0 (a shorted
/// thermistor, below `raw_min`). `enabled` records the driver-enable pin
/// writes (the HAL call that really de-energises a driver).
#[derive(Default, Debug)]
struct Tm {
    now: Tick,
    heater: bool,
    shorted: bool,
    enabled: [bool; 2],
}

impl Clock for Tm {
    fn now(&self) -> Tick {
        self.now
    }
}
impl Pins for Tm {
    fn pin_count(&self) -> u8 {
        0
    }
    fn toggle(&mut self, _pin: u8) {}
}
impl StepOutput for Tm {
    fn step(&mut self, _motor: u8, _steps: i32) {}
    fn set_enabled(&mut self, motor: u8, on: bool) {
        self.enabled[usize::from(motor)] = on;
    }
}
impl Sensors for Tm {
    fn sensor_count(&self) -> u8 {
        0
    }
    fn read(&mut self, _sensor: u8) -> u16 {
        0
    }
}
impl DeviceIdentity for Tm {}
impl crate::EddyProbes for Tm {}
impl crate::LoadCells for Tm {}
impl crate::Leds for Tm {}
impl crate::Accelerometers for Tm {}
impl Thermal for Tm {
    fn adc_count(&self) -> u8 {
        1
    }
    fn adc_read(&mut self, _ch: u8) -> Option<u16> {
        Some(if self.shorted { 0 } else { 3000 })
    }
    fn heater_count(&self) -> u8 {
        1
    }
    fn set_heater(&mut self, _h: u8, on: bool) {
        self.heater = on;
    }
    fn heat_without_watchdog(&self) -> bool {
        true
    }
}

struct Out(Vec<Vec<u8>>, [u8; BUF]);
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

fn cfg() -> Config {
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
    }
}

fn encode_req<T: serde::Serialize>(key: WireKey, seq: u8, body: &T) -> Vec<u8> {
    let mut buf = [0u8; BUF];
    let n = encode(&mut buf, key, seq, body).unwrap();
    buf[..n].to_vec()
}

/// One thread driving both contexts the way a single firmware core does.
struct Rig<'a> {
    m: MC<'a>,
    l: LC<'a>,
    hm: Tm,
    hl: Tm,
    out: Out,
    seq: u8,
}

impl<'a> Rig<'a> {
    fn new(sh: &'a mut Sh) -> Self {
        let (m, l) = ctx::split(&mut sh.s, &mut sh.c, &Tm::default(), cfg());
        Self {
            m,
            l,
            hm: Tm::default(),
            hl: Tm::default(),
            out: Out::default(),
            seq: 0,
        }
    }

    /// One motion tick (fast path + one chore of the rotation).
    fn tick(&mut self) {
        self.hm.now = self.hm.now.wrapping_add(10);
        self.m.tick(&mut self.hm);
    }

    fn pump(&mut self) {
        self.l.pump(&mut self.out);
    }

    /// Wait until M and H took every forwarded command in and the replies
    /// are out (the firmware's receive rule).
    fn settle(&mut self) {
        self.pump();
        let mut i = 0;
        while !self.l.ready() {
            i += 1;
            assert!(i < 100_000, "stuck waiting for LinkCtx::ready");
            self.tick();
            self.pump();
        }
    }

    /// Board code's receive loop: wait until ready, then handle. The
    /// request restarts the host-loss timer (as the firmware's dispatch).
    fn send<T: serde::Serialize>(&mut self, key: WireKey, body: &T) {
        self.settle();
        self.seq = self.seq.wrapping_add(1);
        let msg = encode_req(key, self.seq, body);
        self.hl.now = self.hm.now;
        let now = self.hl.now;
        self.l.handle(&mut self.hl, &msg, now, &mut self.out);
    }

    /// Enable `motor` and wait for M's reply (the device-side answer).
    fn enable(&mut self, motor: u8) {
        self.send(
            MotorEnableEp::REQ_ID,
            &MotorEnable {
                motor,
                enable: true,
            },
        );
        // M answers into the ring on its next tick.
        self.tick();
        self.pump();
        let v = self.out.take::<EnableResult>(MotorEnableEp::RESP_ID);
        assert_eq!(v.len(), 1);
        assert!(v[0].is_ok(), "{v:?}");
        assert!(self.hm.enabled[usize::from(motor)], "driver pin on");
    }

    /// Join `motors` into stop group 1 (no keepalive) and wait for M's
    /// reply.
    fn join(&mut self, motors: u8) {
        self.send(
            GroupJoinEp::REQ_ID,
            &GroupJoin {
                group: GroupRef { group: 1, seq: 7 },
                motors,
                keepalive_ticks: 0,
            },
        );
        self.tick();
        self.pump();
        let v = self.out.take::<JoinResult>(GroupJoinEp::RESP_ID);
        assert_eq!(v.len(), 1);
        assert!(v[0].is_ok(), "{v:?}");
    }

    /// Start a long stream on `motor` (L answers at once; M takes the
    /// segment in when its start tick is due).
    fn start_long(&mut self, motor: u8) {
        let now = self.hm.now;
        self.send(
            StartStream::REQ_ID,
            &StreamStart {
                motor,
                seq: 0,
                start: now.wrapping_add(100),
                end: false,
                segment: WireSegment {
                    duration: 1_000_000,
                    d1: 0,
                    d2: 0,
                    d3: 0,
                },
            },
        );
        let v = self.out.take::<EnqueueResult>(StartStream::RESP_ID);
        assert_eq!(v.len(), 1);
        assert!(v[0].is_ok(), "{v:?}");
    }

    /// Advance device time by `ms` in 10-tick motion ticks, pumping L's
    /// transmit path; returns every fault published during the run.
    fn advance(&mut self, ms: u64) -> Vec<Fault> {
        let target = self.hm.now.wrapping_add((ms * 1000) as u32);
        let mut faults = Vec::new();
        while self.hm.now != target {
            self.tick();
            self.pump();
            faults.extend(self.out.take::<Fault>(FaultTopic::TOPIC_ID));
        }
        faults
    }
}

/// Configure heater 0, drive it on for a 2 s hold and shorten the host-loss
/// timeout to 1 s.
fn heat_up(r: &mut Rig) {
    heat_for_2s(r);
    // A short host-loss timeout (a host message that also restarts the
    // timer), so the 2 s hold outlives it and host loss wins.
    r.send(HostTimeoutEp::REQ_ID, &Some(HostTimeout::Millis(1000)));
    r.settle();
}

/// Configure heater 0 and drive it on for a 2 s hold (default host-loss
/// timeout, 5 s).
fn heat_for_2s(r: &mut Rig) {
    r.send(
        HeaterConfigEp::REQ_ID,
        &HeaterConfig {
            heater: 0,
            channel: 0,
            rising: false,
            raw_min: 1_000,
            raw_max: 64_000,
            raw_hot: 8_000,
            max_duty: u16::MAX,
            pwm_period_ms: 100,
            max_jump: 4_000,
            stuck_reports: thermal::MAX_STUCK_REPORTS,
            runaway: RunawayRule {
                min_duty: 60_000,
                window_ms: 10_000,
                min_rise: 300,
            },
        },
    );
    // H answers HeaterConfig on its next chore.
    r.settle();
    let v = r.out.take::<ThermalResult>(HeaterConfigEp::RESP_ID);
    assert_eq!(v, [Ok(())], "{v:?}");
    let until = r.hm.now.wrapping_add(2 * 1_000_000);
    r.send(
        HeaterSetTopic::TOPIC_ID,
        &HeaterSet {
            heater: 0,
            duty: u16::MAX,
            until,
        },
    );
    // H applies the set and the thermal chore switches the heater on.
    r.advance(10);
    assert!(r.hm.heater, "heater on after the set");
}

/// Host-loss expiry (the watchdog in H): the devices halts and releases,
/// a `HostLost` `Shutdown` fault is published once, and no further fault
/// while the silence continues.
#[test]
// Seconds of simulated ticks: too slow under Miri; the split-context unsafe-adjacent paths stay covered by the other ctx_ tests.
#[cfg_attr(miri, ignore = "seconds of simulated ticks: too slow under Miri")]
fn ctx_host_expiry_halts_releases_and_faults() {
    let mut sh = Box::<Sh>::default();
    let mut r = Rig::new(&mut sh);
    r.enable(1);
    assert!(r.l.motor_enabled(1));
    assert!(r.advance(4_990).is_empty());
    assert!(r.l.motor_enabled(1));
    assert!(r.hm.enabled[1]);
    let f = r.advance(20);
    assert!(!r.l.motor_enabled(1), "released at the timeout");
    assert!(!r.hm.enabled[1], "driver pin off at the timeout");
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].code, FaultCode::HostLost);
    assert_eq!(f[0].severity, Severity::Shutdown);
    assert_eq!(f[0].detail, 5_000);
    // Once only: the rest of a long silence stays quiet.
    assert!(r.advance(10_000).is_empty());
    assert!(!r.l.host_active());
}

/// Host-loss expiry with motion running and a stop group joined: H's halt
/// request stops the stream and clears the group (the group clear is
/// `STOP_HALT`'s alone; the `Shutdown` fault's own stop does not do it),
/// and the drivers are released at the pin.
#[test]
// Seconds of simulated ticks: too slow under Miri; the split-context unsafe-adjacent paths stay covered by the other ctx_ tests.
#[cfg_attr(miri, ignore = "seconds of simulated ticks: too slow under Miri")]
fn ctx_host_expiry_with_motion_running_halts_and_clears_groups() {
    let mut sh = Box::<Sh>::default();
    let mut r = Rig::new(&mut sh);
    r.enable(0);
    r.enable(1);
    r.join(0b10);
    r.start_long(0);
    assert!(r.advance(4_000).is_empty());
    assert!(r.m.motor_busy(0), "stream still running before the timeout");
    let f = r.advance(1_100);
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(
        (f[0].code, f[0].severity),
        (FaultCode::HostLost, Severity::Shutdown)
    );
    assert!(!r.m.motor_busy(0), "motion stopped at the timeout");
    assert!(r.l.motion_idle());
    assert_eq!(r.hm.enabled, [false, false], "driver pins off");
}

/// Host-loss expiry turns every heater off (H's heater-off on the same
/// tick as the halt), and the latched fault is `HostLost` `Shutdown`.
#[test]
// Seconds of simulated ticks: too slow under Miri; the split-context unsafe-adjacent paths stay covered by the other ctx_ tests.
#[cfg_attr(miri, ignore = "seconds of simulated ticks: too slow under Miri")]
fn ctx_host_expiry_turns_heaters_off() {
    let mut sh = Box::<Sh>::default();
    let mut r = Rig::new(&mut sh);
    heat_up(&mut r);
    // A bare poll loop (no host message): the rest of the silence counts.
    let f = r.advance(1_100);
    assert!(!r.hm.heater, "heaters off on host loss");
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(
        (f[0].code, f[0].severity),
        (FaultCode::HostLost, Severity::Shutdown)
    );
}

/// A link disconnect stops motion at once (L forces it) while the drivers
/// stay enabled until the host-loss timeout then releases them.
#[test]
// Seconds of simulated ticks: too slow under Miri; the split-context unsafe-adjacent paths stay covered by the other ctx_ tests.
#[cfg_attr(miri, ignore = "seconds of simulated ticks: too slow under Miri")]
fn ctx_link_lost_stops_motion_now_and_releases_later() {
    let mut sh = Box::<Sh>::default();
    let mut r = Rig::new(&mut sh);
    r.enable(0);
    r.enable(1);
    r.start_long(0);
    r.advance(500);
    assert!(r.m.motor_busy(0));
    r.l.host_link_lost(&mut r.hl);
    // The fault is latched in L at once; M takes the halt on its next
    // tick (the split contexts' one-tick latency).
    r.tick();
    r.pump();
    assert!(!r.m.motor_busy(0), "motion stopped within one tick");
    assert!(r.l.motor_enabled(0) && r.l.motor_enabled(1), "drivers held");
    assert_eq!(r.hm.enabled, [true, true], "driver pins held");
    let f = r.out.take::<Fault>(FaultTopic::TOPIC_ID);
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(
        (f[0].code, f[0].severity, f[0].detail),
        (FaultCode::HostLost, Severity::StopMotion, 0)
    );
    // The timer counts from the last host message, not the disconnect.
    assert!(r.advance(4_400).is_empty());
    assert!(r.l.motor_enabled(0));
    assert_eq!(r.hm.enabled, [true, true]);
    let f = r.advance(200);
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(f[0].severity, Severity::Shutdown);
    assert!(!r.l.motor_enabled(0) && !r.l.motor_enabled(1));
    assert_eq!(r.hm.enabled, [false, false], "driver pins off");
    assert_eq!(r.l.fault().map(|f| f.severity), Some(Severity::StopMotion));
}

/// Heater hold deadline expiry (H's thermal chore, no host loss): the
/// heater goes off at the deadline with a `HeaterDeadline` warning, not
/// before.
#[test]
// Seconds of simulated ticks: too slow under Miri; the split-context unsafe-adjacent paths stay covered by the other ctx_ tests.
#[cfg_attr(miri, ignore = "seconds of simulated ticks: too slow under Miri")]
fn ctx_heater_deadline_expiry_turns_heater_off() {
    let mut sh = Box::<Sh>::default();
    let mut r = Rig::new(&mut sh);
    heat_for_2s(&mut r);
    let f = r.advance(1_900);
    assert!(f.is_empty(), "{f:?}");
    assert!(r.hm.heater, "still on before the deadline");
    let f = r.advance(200);
    assert!(!r.hm.heater, "off at the deadline");
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(
        (f[0].source, f[0].code, f[0].severity),
        (
            FaultSource::Heater(0),
            FaultCode::HeaterDeadline,
            Severity::Warning
        )
    );
}

/// A thermal fault in H (shorted sensor) turns the heater off, stops
/// motion through H's stop word on M's next tick, and reaches the host
/// through L.
#[test]
// Seconds of simulated ticks: too slow under Miri; the split-context unsafe-adjacent paths stay covered by the other ctx_ tests.
#[cfg_attr(miri, ignore = "seconds of simulated ticks: too slow under Miri")]
fn ctx_thermal_fault_turns_heater_off_and_stops_motion() {
    let mut sh = Box::<Sh>::default();
    let mut r = Rig::new(&mut sh);
    r.enable(0);
    r.start_long(0);
    heat_for_2s(&mut r);
    assert!(r.advance(100).is_empty());
    assert!(r.m.motor_busy(0));
    r.hm.shorted = true;
    // Limits are checked once per report period (`thermal::REPORT_HZ`).
    let f = r.advance(400);
    assert!(!r.hm.heater, "heater off on the thermal fault");
    assert!(!r.m.motor_busy(0), "motion stopped");
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(
        (f[0].source, f[0].code, f[0].severity),
        (
            FaultSource::Heater(0),
            FaultCode::SensorRange,
            Severity::StopMotion
        )
    );
    assert_eq!(r.l.fault().map(|f| f.code), Some(FaultCode::SensorRange));
}

/// `next_sample`: `None` without a running stream (and for a motor past
/// the table), the next window's start while one runs, moving on with
/// the stream, `None` again once it stopped.
#[test]
#[cfg_attr(miri, ignore = "seconds of simulated ticks: too slow under Miri")]
fn ctx_next_sample_follows_the_running_stream() {
    let mut sh = Box::<Sh>::default();
    let mut r = Rig::new(&mut sh);
    assert_eq!(r.m.next_sample(0), None);
    r.enable(0);
    r.start_long(0);
    assert!(r.advance(1_000).is_empty());
    let a = r.m.next_sample(0).expect("the stream runs");
    assert!(r.advance(1_000).is_empty());
    let b = r.m.next_sample(0).expect("the stream runs");
    // Moved on with the stream by the time advanced (whatever its unit).
    assert!((b.wrapping_sub(a) as i32) > 0, "{a} {b}");
    assert_eq!(r.m.next_sample(1), None);
    assert_eq!(r.m.next_sample(200), None);
    // Host loss stops the stream.
    let _ = r.advance(5_000);
    assert!(!r.m.motor_busy(0));
    assert_eq!(r.m.next_sample(0), None);
}

/// `next_sample` for a stream queued for later: `Some` with the stream's
/// start from the tick that takes it in, long before the start (here
/// 50 ms ahead), with `motor_busy`; the caller caps any fill it makes from
/// it (the contract on `MotionCtx::next_sample`).
#[test]
fn ctx_next_sample_of_a_queued_stream_is_its_start() {
    let mut sh = Box::<Sh>::default();
    let mut r = Rig::new(&mut sh);
    r.enable(0);
    let start = r.hm.now.wrapping_add(50_000);
    r.send(
        StartStream::REQ_ID,
        &StreamStart {
            motor: 0,
            seq: 0,
            start,
            end: false,
            segment: WireSegment {
                duration: 1_000_000,
                d1: 0,
                d2: 0,
                d3: 0,
            },
        },
    );
    let v = r.out.take::<EnqueueResult>(StartStream::RESP_ID);
    assert!(v[0].is_ok(), "{v:?}");
    for _ in 0..3 {
        r.tick();
        r.pump();
    }
    assert!((start.wrapping_sub(r.hm.now) as i32) > 40_000);
    assert!(r.m.motor_busy(0));
    assert_eq!(r.m.next_sample(0), Some(start));
}
