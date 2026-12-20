// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host-loss watchdog (`kiseki/host/timeout`).
extern crate std;
use super::*;
use std::vec::Vec;

const BUF: usize = 255;
/// Mock tick rate: 1 MHz, so one u32 wrap every ~4295 s.
const HZ: u32 = 1_000_000;

#[derive(Default, Debug)]
struct Mock {
    now: Tick,
    enables: Vec<(u8, bool)>,
    /// One ADC channel (thermal reports are due while a host is active).
    adc: bool,
}

impl Clock for Mock {
    fn now(&self) -> Tick {
        self.now
    }
}
impl Pins for Mock {
    fn pin_count(&self) -> u8 {
        1
    }
    fn toggle(&mut self, _pin: u8) {}
}
impl StepOutput for Mock {
    fn step(&mut self, _motor: u8, _steps: i32) {}
    fn set_enabled(&mut self, motor: u8, on: bool) {
        self.enables.push((motor, on));
    }
}
impl DeviceIdentity for Mock {}
impl crate::EddyProbes for Mock {}
impl crate::LoadCells for Mock {}
impl crate::Leds for Mock {}
impl crate::Accelerometers for Mock {}
impl Thermal for Mock {
    fn adc_count(&self) -> u8 {
        u8::from(self.adc)
    }
    fn adc_read(&mut self, _ch: u8) -> Option<u16> {
        Some(3000)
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

struct Out(Vec<Vec<u8>>, [u8; BUF]);
impl Outbox for Out {
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull> {
        Ok(&mut self.1)
    }
    fn commit(&mut self, len: usize) {
        self.0.push(self.1[..len].to_vec());
    }
}
fn out() -> Out {
    Out(Vec::new(), [0; BUF])
}
impl Out {
    fn all<T: for<'a> serde::Deserialize<'a>>(&mut self, key: WireKey) -> Vec<T> {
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

type Dev = Device<Mock, 2, 4, 2>;

fn dev_at(now: Tick) -> Dev {
    let hal = Mock {
        now,
        ..Mock::default()
    };
    Device::new(
        hal,
        Config {
            board_hash: 0,
            link: LinkKind::Virtual,
            tick_rate_hz: HZ,
            motion_tick_ticks: 10,
            max_segment_order: 3,
            max_message: BUF as u16,
            max_steps_per_tick: 8,
            bootloader: BootloaderKind::Simulated,
            reset_cause: ResetCause::default(),
            watchdog: false,
            bench: false,
        },
    )
}

fn send<T: Serialize>(d: &mut Dev, o: &mut Out, key: WireKey, body: &T) {
    let mut buf = [0u8; BUF];
    let n = encode(&mut buf, key, 1, body).unwrap();
    d.handle(&buf[..n], o);
}

fn set(d: &mut Dev, r: HostTimeoutReq) -> HostTimeoutResult {
    let mut o = out();
    send(d, &mut o, HostTimeoutEp::REQ_ID, &r);
    let v = o.all::<HostTimeoutResult>(HostTimeoutEp::RESP_ID);
    assert_eq!(v.len(), 1);
    v[0]
}

fn enable(d: &mut Dev, motor: u8) {
    let mut o = out();
    send(
        d,
        &mut o,
        MotorEnableEp::REQ_ID,
        &MotorEnable {
            motor,
            enable: true,
        },
    );
    let v = o.all::<EnableResult>(MotorEnableEp::RESP_ID);
    assert!(v[0].is_ok(), "{v:?}");
}

/// The session's lifeline (`kiseki/host/alive`).
fn ping(d: &mut Dev) {
    let mut o = out();
    send(d, &mut o, HostAliveEp::REQ_ID, &());
    assert_eq!(o.all::<ClockSample>(HostAliveEp::RESP_ID).len(), 1);
}

/// Every host -> device message the table marks as never counting (and
/// the read form of every `OnWrite` one), each answered as usual.
fn read_poll(d: &mut Dev) {
    let mut o = out();
    send(d, &mut o, Identify::REQ_ID, &());
    send(d, &mut o, Describe::REQ_ID, &());
    send(d, &mut o, ChipIdEp::REQ_ID, &());
    send(d, &mut o, GetClock::REQ_ID, &());
    send(d, &mut o, Position::REQ_ID, &GetPosition { motor: 0 });
    send(d, &mut o, GroupListEp::REQ_ID, &());
    send(d, &mut o, InputReadEp::REQ_ID, &());
    send(d, &mut o, DriverInfoEp::REQ_ID, &0u8);
    send(
        d,
        &mut o,
        DriverRegEp::REQ_ID,
        &DriverReg {
            motor: 0,
            reg: 0x6f,
            write: None,
        },
    );
    let q: HostTimeoutReq = None;
    send(d, &mut o, HostTimeoutEp::REQ_ID, &q);
    send(d, &mut o, SystemInfoEp::REQ_ID, &());
    send(
        d,
        &mut o,
        TimingEp::REQ_ID,
        &TimingReq {
            page: 0,
            reset: false,
        },
    );
    send(d, &mut o, LinkStatsEp::REQ_ID, &());
    send(d, &mut o, ThermalInfoEp::REQ_ID, &());
    send(d, &mut o, EddyProbeStatsEp::REQ_ID, &0u8);
    send(d, &mut o, LedInfoEp::REQ_ID, &());
    send(d, &mut o, MotorGroupGetEp::REQ_ID, &());
    assert_eq!(o.all::<ClockSample>(GetClock::RESP_ID).len(), 1);
    assert_eq!(o.all::<Identity>(Identify::RESP_ID).len(), 1);
}

/// ksk-ah7s: no read keeps a dead host's drivers: polled every 100 ms
/// with every read the table lists, the drivers release at the timeout
/// counted from the last counted message, never re-enabled.
#[test]
fn reads_never_keep_it_alive() {
    // Every read key in the table is polled (pinned here so a new read
    // endpoint gets added to `read_poll`).
    let reads = ENDPOINTS
        .iter()
        .filter(|e| e.liveness == Liveness::Never)
        .count();
    assert_eq!(reads, 15, "add the new read endpoint to read_poll");
    let mut d = dev_at(0xFFFF_0000);
    enable(&mut d, 0);
    let mut released_at = None;
    for i in 0..600u32 {
        read_poll(&mut d);
        let f = run(&mut d, 100, 100);
        if released_at.is_none() && !d.motor_enabled(0) {
            assert_eq!(f.len(), 1);
            assert_eq!(f[0].code, FaultCode::HostLost);
            released_at = Some((i + 1) * 100);
        }
    }
    assert_eq!(released_at, Some(5_000));
    assert!(!d.motor_enabled(0));
}

/// The write forms of the `OnWrite` endpoints count (a timeout set here).
#[test]
fn a_timeout_set_counts_a_query_does_not() {
    let mut d = dev_at(0);
    enable(&mut d, 0);
    for _ in 0..3 {
        assert!(run(&mut d, 4_000, 100).is_empty());
        let mut o = out();
        let q: HostTimeoutReq = Some(HostTimeout::Millis(5_000));
        send(&mut d, &mut o, HostTimeoutEp::REQ_ID, &q);
    }
    assert!(d.motor_enabled(0));
    let mut o = out();
    let q: HostTimeoutReq = None;
    send(&mut d, &mut o, HostTimeoutEp::REQ_ID, &q);
    assert_eq!(run(&mut d, 5_000, 100).len(), 1);
    assert!(!d.motor_enabled(0));
}

/// ksk-ah7s review 6: a request that commanded nothing does not restart the
/// timer: undecodable bodies of every counting endpoint (enable, heater,
/// PWM output, driver register, timeout) and a refused driver-register write
/// (no such motor), repeated every 4 s, leave the drivers to release at
/// the timeout counted from the last accepted command.
#[test]
fn undecodable_and_refused_requests_do_not_count() {
    let mut d = dev_at(0);
    enable(&mut d, 0);
    let mut released_at = None;
    for i in 0..8u32 {
        let mut o = out();
        // Bodies that do not decode: empty for the structs, a bad `Option`
        // tag for the timeout.
        send(&mut d, &mut o, MotorEnableEp::REQ_ID, &());
        send(&mut d, &mut o, HeaterSetTopic::TOPIC_ID, &());
        send(&mut d, &mut o, PwmSetTopic::TOPIC_ID, &());
        send(&mut d, &mut o, DriverRegEp::REQ_ID, &());
        send(&mut d, &mut o, HostTimeoutEp::REQ_ID, &9u8);
        // A well-formed write the device refuses (no motor 7).
        let w = DriverReg {
            motor: 7,
            reg: 0x10,
            write: Some(1),
        };
        send(&mut d, &mut o, DriverRegEp::REQ_ID, &w);
        let res = o.all::<DriverRegResult>(DriverRegEp::RESP_ID);
        assert!(res.iter().any(|r| r.is_err()), "{res:?}");
        let f = run(&mut d, 1_000, 100);
        if released_at.is_none() && !d.motor_enabled(0) {
            assert_eq!(f.len(), 1, "{f:?}");
            assert_eq!(f[0].code, FaultCode::HostLost);
            released_at = Some((i + 1) * 1_000);
        }
    }
    // The default timeout is 5 s from the enable.
    assert_eq!(released_at, Some(5_000));
}

/// The plain clock exchange is a read now; the lifeline counts.
#[test]
fn clock_is_a_read_host_alive_counts() {
    let mut d = dev_at(0);
    enable(&mut d, 0);
    for _ in 0..3 {
        assert!(run(&mut d, 4_000, 100).is_empty());
        ping(&mut d);
    }
    assert!(d.motor_enabled(0));
    let mut o = out();
    send(&mut d, &mut o, GetClock::REQ_ID, &());
    assert_eq!(run(&mut d, 5_000, 100).len(), 1);
    assert!(!d.motor_enabled(0));
}

/// Advance `ms` of device time in steps of at most `step_ms`, polling after
/// each; returns every fault published.
fn run(d: &mut Dev, ms: u64, step_ms: u64) -> Vec<Fault> {
    let mut faults = Vec::new();
    let mut left = ms;
    while left > 0 {
        let s = left.min(step_ms);
        left -= s;
        let ticks = (s * u64::from(HZ) / 1000) as u32;
        d.hal_mut().now = d.hal().now.wrapping_add(ticks);
        let mut o = out();
        d.poll(&mut o);
        faults.extend(o.all::<Fault>(FaultTopic::TOPIC_ID));
    }
    faults
}

#[test]
fn boots_with_default_and_query_reports_it() {
    let mut d = dev_at(7);
    assert_eq!(
        d.host_timeout(),
        HostTimeout::Millis(HOST_TIMEOUT_DEFAULT_MS)
    );
    assert_eq!(set(&mut d, None), Ok(HostTimeout::Millis(5_000)));
}

#[test]
fn expiry_halts_and_releases_once() {
    let mut d = dev_at(100);
    enable(&mut d, 1);
    assert!(run(&mut d, 4_990, 10).is_empty());
    assert!(d.motor_enabled(1));
    let f = run(&mut d, 20, 10);
    assert!(!d.motor_enabled(1));
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].code, FaultCode::HostLost);
    assert_eq!(f[0].severity, Severity::Shutdown);
    assert_eq!(f[0].detail, 5_000);
    assert_eq!(d.fault().map(|f| f.code), Some(FaultCode::HostLost));
    // Acted on once: no further faults while the silence continues.
    assert!(run(&mut d, 60_000, 1_000).is_empty());
    // The host comes back: clear, re-enable works, the timer runs again.
    let mut o = out();
    send(&mut d, &mut o, ClearFaultEp::REQ_ID, &ClearFault);
    enable(&mut d, 1);
    assert!(run(&mut d, 4_000, 100).is_empty());
    assert!(d.motor_enabled(1));
    assert_eq!(run(&mut d, 1_100, 100).len(), 1);
    assert!(!d.motor_enabled(1));
}

#[test]
fn idle_expiry_is_silent() {
    let mut d = dev_at(0);
    assert!(run(&mut d, 10_000, 100).is_empty());
    assert_eq!(d.fault(), None);
    assert!(d.hal().enables.is_empty());
}

#[test]
fn traffic_keeps_it_alive() {
    let mut d = dev_at(0xFFFF_0000);
    enable(&mut d, 0);
    for _ in 0..30 {
        assert!(run(&mut d, 4_900, 100).is_empty());
        ping(&mut d);
    }
    assert!(d.motor_enabled(0));
}

#[test]
fn unknown_key_does_not_count_as_host() {
    let mut d = dev_at(0);
    enable(&mut d, 0);
    for _ in 0..6 {
        run(&mut d, 1_000, 100);
        let mut o = out();
        d.handle(&[0x00, 0xEE, 0x01], &mut o); // 1-byte key nobody uses
        d.handle(&[0xFF], &mut o); // bad header
    }
    assert!(!d.motor_enabled(0));
}

#[test]
fn off_never_releases() {
    let mut d = dev_at(0);
    assert_eq!(set(&mut d, Some(HostTimeout::Off)), Ok(HostTimeout::Off));
    enable(&mut d, 0);
    // 3 h of silence, several tick wraps at 1 MHz.
    assert!(run(&mut d, 3 * 3_600_000, 100_000).is_empty());
    assert!(d.motor_enabled(0));
    // Turning it back on counts from the set (a host message).
    assert_eq!(
        set(&mut d, Some(HostTimeout::Millis(2_000))),
        Ok(HostTimeout::Millis(2_000))
    );
    assert!(run(&mut d, 1_900, 100).is_empty());
    assert_eq!(run(&mut d, 200, 100).len(), 1);
    assert!(!d.motor_enabled(0));
}

#[test]
fn bounds() {
    let mut d = dev_at(0);
    for bad in [
        0,
        1,
        HOST_TIMEOUT_MIN_MS - 1,
        HOST_TIMEOUT_MAX_MS + 1,
        u32::MAX,
    ] {
        assert_eq!(
            set(&mut d, Some(HostTimeout::Millis(bad))),
            Err(HostTimeoutError::OutOfRange)
        );
    }
    assert_eq!(
        d.host_timeout(),
        HostTimeout::Millis(HOST_TIMEOUT_DEFAULT_MS)
    );
    for ok in [HOST_TIMEOUT_MIN_MS, HOST_TIMEOUT_MAX_MS] {
        assert_eq!(
            set(&mut d, Some(HostTimeout::Millis(ok))),
            Ok(HostTimeout::Millis(ok))
        );
    }
}

#[test]
fn long_timeouts_work_across_wraps() {
    // 24 h at 1 MHz is ~20 wraps of the u32 tick; start just before one.
    let mut d = dev_at(u32::MAX - 1_000);
    let ms = HOST_TIMEOUT_MAX_MS;
    set(&mut d, Some(HostTimeout::Millis(ms))).unwrap();
    enable(&mut d, 0);
    assert!(run(&mut d, u64::from(ms) - 1_000, 100_000).is_empty());
    assert!(d.motor_enabled(0));
    assert_eq!(run(&mut d, 2_000, 100).len(), 1);
    assert!(!d.motor_enabled(0));
    // One hour on a fast 8 MHz-like scale is covered by the same counter:
    // 1 h at 1 MHz already wraps once.
    let mut d = dev_at(0x8000_0000);
    set(&mut d, Some(HostTimeout::Millis(3_600_000))).unwrap();
    enable(&mut d, 1);
    assert!(run(&mut d, 3_599_000, 60_000).is_empty());
    assert!(d.motor_enabled(1));
    assert_eq!(run(&mut d, 2_000, 100).len(), 1);
}

fn start_long(d: &mut Dev, motor: u8) {
    let now = d.hal().now;
    let s = StreamStart {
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
    };
    let mut o = out();
    send(d, &mut o, StartStream::REQ_ID, &s);
    let v = o.all::<EnqueueResult>(StartStream::RESP_ID);
    assert!(v[0].is_ok(), "{v:?}");
}

#[test]
fn silence_mid_move_stops_and_releases() {
    let mut d = dev_at(1_000);
    enable(&mut d, 0);
    start_long(&mut d, 0);
    run(&mut d, 1_000, 10);
    assert!(d.motor_busy(0));
    let f = run(&mut d, 4_100, 10);
    assert!(!d.motor_busy(0) && !d.motor_enabled(0));
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].severity, Severity::Shutdown);
}

#[test]
fn link_lost_stops_motion_now_and_releases_later() {
    let mut d = dev_at(1_000);
    enable(&mut d, 0);
    enable(&mut d, 1);
    start_long(&mut d, 0);
    run(&mut d, 500, 10);
    assert!(d.motor_busy(0));
    d.host_link_lost();
    assert!(!d.motor_busy(0));
    assert!(d.motor_enabled(0) && d.motor_enabled(1));
    let f = run(&mut d, 10, 10);
    assert_eq!(f.len(), 1);
    assert_eq!(
        (f[0].code, f[0].severity, f[0].detail),
        (FaultCode::HostLost, Severity::StopMotion, 0)
    );
    // The timer counts from the last host message, not from the disconnect.
    assert!(run(&mut d, 4_400, 100).is_empty());
    assert!(d.motor_enabled(0));
    let f = run(&mut d, 200, 100);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].severity, Severity::Shutdown);
    assert!(!d.motor_enabled(0) && !d.motor_enabled(1));
    // The first latched fault (the disconnect) stays latched.
    assert_eq!(d.fault().map(|f| f.severity), Some(Severity::StopMotion));
}

#[test]
fn link_lost_then_quick_reconnect_keeps_drivers() {
    let mut d = dev_at(1_000);
    enable(&mut d, 0);
    d.host_link_lost();
    // Idle: no fault for a disconnect without motion.
    assert!(run(&mut d, 2_000, 100).is_empty());
    assert_eq!(d.fault(), None);
    // A new host speaks within the timeout.
    ping(&mut d);
    assert!(run(&mut d, 4_000, 100).is_empty());
    assert!(d.motor_enabled(0));
}

#[test]
fn limit_is_cached_in_ticks_when_set() {
    // The per-tick check compares against a cached tick count; it must
    // follow every change of the setting (default, set, off, set again).
    let mut d = dev_at(0);
    assert_eq!(
        d.host_limit_ticks(),
        Some(u64::from(HOST_TIMEOUT_DEFAULT_MS) * 1000)
    );
    set(&mut d, Some(HostTimeout::Millis(1500))).unwrap();
    assert_eq!(d.host_limit_ticks(), Some(1_500_000));
    set(&mut d, Some(HostTimeout::Off)).unwrap();
    assert_eq!(d.host_limit_ticks(), None);
    // A refused value leaves the cache alone.
    assert!(set(&mut d, Some(HostTimeout::Millis(1))).is_err());
    assert_eq!(d.host_limit_ticks(), None);
    set(&mut d, Some(HostTimeout::Millis(1000))).unwrap();
    enable(&mut d, 0);
    assert!(run(&mut d, 990, 10).is_empty());
    let f = run(&mut d, 20, 10);
    assert_eq!(f.len(), 1);
    assert_eq!((f[0].code, f[0].detail), (FaultCode::HostLost, 1000));
    assert_eq!(
        crate::house::host_limit_ticks(HostTimeout::Millis(u32::MAX), u32::MAX),
        Some(u64::from(u32::MAX) * u64::from(u32::MAX) / 1000)
    );
}

/// An image without the eddy probe (`EddyProbes::EDDY_PROBE` false, the
/// default) has no `kiseki/eddy-probe/stats` handler: the request is an
/// unknown key (`ldc` review finding 1: its reply encoder costs flash in
/// every image otherwise).
#[test]
fn an_image_without_the_eddy_probe_answers_stats_as_an_unknown_key() {
    let mut d = dev_at(0);
    let mut o = out();
    send(&mut d, &mut o, kiseki_proto::EddyProbeStatsEp::REQ_ID, &0u8);
    assert_eq!(o.0.len(), 1);
    let (h, b) = split(&o.0[0]).unwrap();
    assert!(h.key == ERROR_KEY);
    assert_eq!(decode::<WireError>(b).unwrap(), WireError::UnknownKey);
}

/// The eddy probe config and stream endpoints are compiled out of an image
/// without a probe bus too, like `stats`: each answers an unknown key.
/// Their reply encoders (postcard, inlined per type) would otherwise cost
/// flash in every image.
#[test]
fn an_image_without_the_eddy_probe_answers_config_and_stream_as_unknown_keys() {
    let mut d = dev_at(0);
    let mut o = out();
    send(
        &mut d,
        &mut o,
        kiseki_proto::EddyProbeConfigEp::REQ_ID,
        &EddyProbeConfig {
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
        },
    );
    let (h, b) = split(&o.0[0]).unwrap();
    assert!(h.key == ERROR_KEY);
    assert_eq!(decode::<WireError>(b).unwrap(), WireError::UnknownKey);
    let mut o = out();
    send(
        &mut d,
        &mut o,
        kiseki_proto::EddyProbeStreamEp::REQ_ID,
        &EddyProbeStream {
            eddy_probe: 0,
            decimate: 0,
        },
    );
    let (h, b) = split(&o.0[0]).unwrap();
    assert!(h.key == ERROR_KEY);
    assert_eq!(decode::<WireError>(b).unwrap(), WireError::UnknownKey);
}

/// A HAL without raw sensors (`Sensors::SENSORS` false) has no
/// `kiseki/sensor` handler: `ConfigureSensor` is an unknown key (the
/// sensor chore returns at once there; nothing can configure a sensor).
#[test]
fn an_image_without_sensors_answers_as_an_unknown_key() {
    let mut d = dev_at(0);
    let mut o = out();
    send(
        &mut d,
        &mut o,
        ConfigureSensor::REQ_ID,
        &SensorConfig {
            sensor: 0,
            interval_ticks: 80,
        },
    );
    assert_eq!(o.0.len(), 1);
    let (h, b) = split(&o.0[0]).unwrap();
    assert!(h.key == ERROR_KEY);
    assert_eq!(decode::<WireError>(b).unwrap(), WireError::UnknownKey);
}

/// ksk-qung: a host that only identifies (a refusing bring-up retrying, a
/// tool polling) does not keep a dead host's drivers enabled.
#[test]
fn identify_and_describe_do_not_restart_the_timer() {
    let mut d = dev_at(0);
    enable(&mut d, 0);
    let mut released_at = None;
    for i in 0..30u64 {
        let mut o = out();
        send(&mut d, &mut o, Identify::REQ_ID, &());
        assert_eq!(o.all::<Identity>(Identify::RESP_ID).len(), 1);
        send(&mut d, &mut o, Describe::REQ_ID, &());
        assert_eq!(o.all::<DeviceInfo>(Describe::RESP_ID).len(), 1);
        let f = run(&mut d, 500, 100);
        if released_at.is_none() && !d.motor_enabled(0) {
            assert_eq!(f.len(), 1);
            assert_eq!(f[0].code, FaultCode::HostLost);
            released_at = Some((i + 1) * 500);
        }
    }
    // Released at the timeout counted from the enable (the last session
    // message), not from the last identify.
    assert_eq!(released_at, Some(5_000));
    assert!(!d.host_active());
}

/// Session traffic still restarts it after identifies (a normal bring-up).
#[test]
fn session_traffic_after_identify_keeps_it_alive() {
    let mut d = dev_at(0);
    let mut o = out();
    send(&mut d, &mut o, Identify::REQ_ID, &());
    enable(&mut d, 0);
    for _ in 0..4 {
        assert!(run(&mut d, 4_000, 100).is_empty());
        let mut o = out();
        send(&mut d, &mut o, Identify::REQ_ID, &());
        ping(&mut d);
    }
    assert!(d.motor_enabled(0));
}

/// Review finding 2 of ksk-qung, stated in protocol.md "Host-loss
/// watchdog": a host that has only identified is not an active host. (a)
/// Thermal reports wait for the first counted message, which a bring-up
/// sends right after identify (the clock exchange), before it reads any
/// temperature. (b) On a board whose timer ran out idle `host_active`
/// stays false after an identify, so on CAN such a board accepts an
/// unforced node reset (no session to protect).
#[test]
fn identify_alone_is_not_an_active_host() {
    let mut d = dev_at(0);
    d.hal_mut().adc = true;
    let mut o = out();
    send(&mut d, &mut o, Identify::REQ_ID, &());
    send(&mut d, &mut o, Describe::REQ_ID, &());
    let reports = |d: &mut Dev| {
        let mut n = 0;
        for _ in 0..20 {
            let t = d.hal().now.wrapping_add(10_000);
            d.hal_mut().now = t;
            let mut o = out();
            d.poll(&mut o);
            n += o.all::<ThermalReport>(ThermalTopic::TOPIC_ID).len();
        }
        n
    };
    assert_eq!(reports(&mut d), 0, "no thermal reports to an identify");
    // Past the idle expiry (counted from boot, silent): an identify does
    // not make the host active again.
    assert!(run(&mut d, 6_000, 100).is_empty());
    let mut o = out();
    send(&mut d, &mut o, Identify::REQ_ID, &());
    assert!(!d.host_active(), "identify alone after the timer ran out");
    ping(&mut d);
    assert!(d.host_active());
    assert!(
        reports(&mut d) > 0,
        "reports start on the first counted message"
    );
}

/// Review finding 3 of ksk-qung: an enable that is the first counted
/// message after a silence just under the limit is never released by the
/// timer that its own arrival restarts. Here the enable lands 1 ms before
/// the limit and the device runs on another 10 s with session traffic
/// every 4 s. (The preempted ordering is pinned in
/// `tests_ctx_schedule::enable_right_at_the_limit_restarts_the_timer_first`.)
#[test]
fn enable_just_before_the_limit_is_not_released() {
    let mut d = dev_at(0);
    let mut o = out();
    send(&mut d, &mut o, Identify::REQ_ID, &());
    assert!(run(&mut d, 4_999, 1).is_empty());
    enable(&mut d, 0);
    for _ in 0..3 {
        assert!(run(&mut d, 3_000, 1).is_empty());
        ping(&mut d);
    }
    assert!(d.motor_enabled(0));
}
