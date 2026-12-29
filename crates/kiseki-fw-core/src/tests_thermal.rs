// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Thermal I/O and device-side thermal safety.
extern crate std;
use super::*;
use std::vec::Vec;

const BUF: usize = 255;
const HZ: u32 = 1_000_000;
/// One report period at 1 MHz.
const REPORT: u32 = HZ / thermal::REPORT_HZ;

#[derive(Default, Debug)]
struct Mock {
    now: Tick,
    /// Per channel: the conversion returned (None: stalled).
    adc: [Option<u16>; 2],
    /// Channel 1 is paced: a reading every so many polls (0: an ADC
    /// channel), the last of them first.
    pace: u32,
    polls: u32,
    readings: Vec<u16>,
    heater: [bool; 2],
    pwm: [bool; 2],
    /// (tick, heater, on) on every change.
    log: Vec<(Tick, u8, bool)>,
    cutoffs: u32,
    /// ADC bits (`None`: 12).
    bits: Option<u8>,
    /// Built with the heat-without-watchdog override.
    override_wdg: bool,
    /// PWM outputs driven by hardware PWM.
    hw_pwm: [bool; 2],
    /// Last duty handed to a hardware-PWM output, and how many writes.
    pwm_duty: [Option<u16>; 2],
    duty_writes: u32,
    /// `set_pwm_output` calls for a hardware-PWM output (must stay 0).
    soft_on_hw: u32,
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
    fn step(&mut self, _motor: u8, _steps: i32) {}
}
impl Sensors for Mock {
    fn sensor_count(&self) -> u8 {
        0
    }
    fn read(&mut self, _s: u8) -> u16 {
        0
    }
}
impl DeviceIdentity for Mock {}
impl crate::EddyProbes for Mock {}
impl crate::LoadCells for Mock {}
impl crate::Leds for Mock {}
impl crate::Accelerometers for Mock {}
impl Thermal for Mock {
    fn adc_count(&self) -> u8 {
        2
    }
    fn adc_bits(&self) -> u8 {
        self.bits.unwrap_or(12)
    }
    fn heat_without_watchdog(&self) -> bool {
        self.override_wdg
    }
    fn adc_read(&mut self, ch: u8) -> Option<u16> {
        if self.pace > 0 && ch == 1 {
            self.polls += 1;
            return self
                .polls
                .is_multiple_of(self.pace)
                .then(|| self.readings.pop())
                .flatten();
        }
        self.adc[usize::from(ch)]
    }
    fn adc_paced(&self, ch: u8) -> bool {
        self.pace > 0 && ch == 1
    }
    fn heater_count(&self) -> u8 {
        2
    }
    fn set_heater(&mut self, h: u8, on: bool) {
        // Log level changes only (fw-core also re-asserts unchanged levels).
        if self.heater[usize::from(h)] != on || self.log.is_empty() && on {
            self.log.push((self.now, h, on));
        }
        self.heater[usize::from(h)] = on;
    }
    fn pwm_output_count(&self) -> u8 {
        2
    }
    fn set_pwm_output(&mut self, f: u8, on: bool) {
        if self.hw_pwm[usize::from(f)] {
            self.soft_on_hw += 1;
        }
        self.pwm[usize::from(f)] = on;
    }
    fn pwm_output_hw(&self, f: u8) -> bool {
        self.hw_pwm[usize::from(f)]
    }
    fn set_pwm_output_duty(&mut self, f: u8, duty: u16) {
        self.pwm_duty[usize::from(f)] = Some(duty);
        self.duty_writes += 1;
    }
    fn power_cutoff(&mut self) {
        self.cutoffs += 1;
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

type Dev = Device<Mock, 1, 4, 2>;

fn dev() -> Dev {
    let hal = Mock {
        now: 0xFFF0_0000, // wraps during the tests
        adc: [Some(3000), Some(3000)],
        ..Mock::default()
    };
    dev_with(hal, BootloaderKind::Simulated)
}

fn dev_with(hal: Mock, bootloader: BootloaderKind) -> Dev {
    Device::new(
        hal,
        Config {
            board_hash: 0,
            link: LinkKind::Virtual,
            tick_rate_hz: HZ,
            motion_tick_ticks: 50,
            max_segment_order: 3,
            max_message: BUF as u16,
            max_steps_per_tick: 8,
            bootloader,
            reset_cause: ResetCause::default(),
            watchdog: true,
            bench: false,
        },
    )
}

fn send<T: Serialize>(d: &mut Dev, o: &mut Out, key: WireKey, body: &T) {
    let mut buf = [0u8; BUF];
    let n = encode(&mut buf, key, 1, body).unwrap();
    d.handle(&buf[..n], o);
}

/// NTC-like limits around a reading of 3000 per conversion (48 000 raw):
/// hotter = lower.
fn cfg(heater: u8) -> HeaterConfig {
    HeaterConfig {
        heater,
        channel: heater,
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
    }
}

fn configure(d: &mut Dev, c: HeaterConfig) -> ThermalResult {
    let mut o = out();
    send(d, &mut o, HeaterConfigEp::REQ_ID, &c);
    o.all::<ThermalResult>(HeaterConfigEp::RESP_ID)[0]
}

fn set(d: &mut Dev, heater: u8, duty: u16, hold_ms: u32) {
    let mut o = out();
    let until = d.hal().now.wrapping_add(hold_ms * (HZ / 1000));
    send(
        d,
        &mut o,
        HeaterSetTopic::TOPIC_ID,
        &HeaterSet {
            heater,
            duty,
            until,
        },
    );
}

/// Advance in 50-tick motion ticks for `ms` through [`Device::tick`] (the
/// firmware's rotation: thermal every 4th tick), keeping the host alive
/// every 100 ms; returns faults and reports.
fn run(d: &mut Dev, ms: u32) -> (Vec<Fault>, Vec<ThermalReport>) {
    let mut o = out();
    let steps = ms * (HZ / 1000) / 50;
    for i in 0..steps {
        d.hal_mut().now = d.hal().now.wrapping_add(50);
        if i % 2000 == 0 {
            send(d, &mut o, HostAliveEp::REQ_ID, &());
        }
        d.tick(&mut o);
    }
    let f = o.all::<Fault>(FaultTopic::TOPIC_ID);
    let r = o.all::<ThermalReport>(ThermalTopic::TOPIC_ID);
    (f, r)
}

/// Keep heater 0 commanded at `duty` for `ms`, re-sending every 250 ms.
fn hold(d: &mut Dev, duty: u16, ms: u32) -> (Vec<Fault>, Vec<ThermalReport>) {
    let mut faults = Vec::new();
    let mut reports = Vec::new();
    for _ in 0..ms / 250 {
        set(d, 0, duty, 2000);
        let (f, r) = run(d, 250);
        faults.extend(f);
        reports.extend(r);
    }
    (faults, reports)
}

#[test]
fn info_and_reports_raw_sums() {
    let mut d = dev();
    let mut o = out();
    send(&mut d, &mut o, ThermalInfoEp::REQ_ID, &());
    let i = o.all::<ThermalInfo>(ThermalInfoEp::RESP_ID)[0];
    assert_eq!(
        (
            i.adc_channels,
            i.adc_bits,
            i.oversample,
            i.heaters,
            i.pwm_outputs
        ),
        (2, 12, 16, 2, 2)
    );
    assert_eq!(i.report_ticks, REPORT);
    assert_eq!(i.configured, 0);
    // 1001 ms: the thermal slot runs every 4th motion tick (200 us here),
    // so the report due at 1000 ms comes up to 200 us later.
    let (_, r) = run(&mut d, 1001);
    assert_eq!(r.len(), 4);
    assert_eq!(r[1].raw[0], 48_000);
    assert_eq!(r[1].raw[2], 0);
}

#[test]
fn unconfigured_heater_is_refused() {
    let mut d = dev();
    set(&mut d, 0, u16::MAX, 2000);
    run(&mut d, 500);
    assert!(d.hal().log.is_empty());
    assert_eq!(d.thermal_refused(), 1);
}

#[test]
fn bad_configurations_are_refused() {
    let mut d = dev();
    let mut c = cfg(0);
    c.raw_hot = 500; // outside min..max
    assert_eq!(configure(&mut d, c), Err(ThermalError::BadLimits));
    let mut c = cfg(0);
    c.raw_max = 65_521; // above 16 x 4095
    assert_eq!(configure(&mut d, c), Err(ThermalError::BadLimits));
    let mut c = cfg(0);
    c.runaway.window_ms = 700_000;
    assert_eq!(configure(&mut d, c), Err(ThermalError::BadLimits));
    let mut c = cfg(0);
    c.channel = 2;
    assert_eq!(configure(&mut d, c), Err(ThermalError::NoSuchChannel));
    assert_eq!(configure(&mut d, cfg(3)), Err(ThermalError::NoSuchOutput));
    assert_eq!(configure(&mut d, cfg(0)), Ok(()));
}

#[test]
fn duty_is_time_proportioned_and_ends_at_the_deadline() {
    let mut d = dev();
    configure(&mut d, cfg(0)).unwrap();
    let t0 = d.hal().now;
    set(&mut d, 0, 65_535 / 4, 1000);
    let (f, _) = run(&mut d, 1500);
    // On 25 % of each 100 ms period, in motion-tick steps.
    let log = &d.hal().log;
    let on_ticks: u32 = log
        .chunks(2)
        .filter(|c| c.len() == 2 && c[0].2 && !c[1].2)
        .map(|c| c[1].0.wrapping_sub(c[0].0))
        .sum();
    assert!((249_000..=251_000).contains(&on_ticks), "{on_ticks}");
    // Off from the deadline on (1 s after the command), and a warning.
    let last = *log.last().unwrap();
    assert!(!last.2);
    assert!(last.0.wrapping_sub(t0) <= 1_000_050);
    assert!(!d.hal().heater[0]);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].code, FaultCode::HeaterDeadline);
    assert_eq!(f[0].severity, Severity::Warning);
    assert!(d.fault().is_none());
}

#[test]
fn deadline_is_cut_to_the_max_hold() {
    let mut d = dev();
    configure(&mut d, cfg(0)).unwrap();
    set(&mut d, 0, u16::MAX, 60_000);
    let (_, r) = run(&mut d, 2900);
    assert!(r.last().unwrap().duty[0] > 0);
    let (f, r) = run(&mut d, 200);
    assert_eq!(r.last().map(|r| r.duty[0]), Some(0));
    assert_eq!(f[0].code, FaultCode::HeaterDeadline);
    // A deadline already in the past turns it off at once.
    set(&mut d, 0, u16::MAX, 0);
    run(&mut d, 10);
    assert!(!d.hal().heater[0]);
}

#[test]
fn over_temperature_latches_cuts_power_and_refuses_until_cleared() {
    let mut d = dev();
    let c = cfg(0);
    configure(&mut d, c).unwrap();
    hold(&mut d, u16::MAX, 500);
    assert!(d.hal().log.iter().any(|e| e.2));
    // Heating fast (100 per conversion per report, below the jump limit)
    // to 450 per conversion = 7200 raw: hotter than raw_hot 8000.
    let mut f = Vec::new();
    for v in (450..3000u16).rev().step_by(100) {
        d.hal_mut().adc[0] = Some(v);
        f.extend(hold(&mut d, u16::MAX, 250).0);
    }
    d.hal_mut().adc[0] = Some(450);
    f.extend(hold(&mut d, u16::MAX, 1000).0);
    let ot: Vec<_> = f.iter().filter(|f| f.code == FaultCode::OverTemp).collect();
    assert_eq!(ot.len(), 1, "{f:?}");
    assert_eq!(ot[0].source, FaultSource::Heater(0));
    assert_eq!(ot[0].severity, Severity::StopMotion);
    assert!(d.fault().is_some());
    assert!(!d.hal().heater[0]);
    assert!(d.hal().cutoffs >= 1);
    // Commands refused while latched.
    let n = d.thermal_refused();
    hold(&mut d, u16::MAX, 500);
    assert!(d.thermal_refused() > n);
    assert!(!d.hal().heater[0]);
    // Cleared and cold again: a command alone does nothing (disarmed);
    // a fresh configuration re-arms.
    for v in (450..=3000u16).step_by(100) {
        d.hal_mut().adc[0] = Some(v);
        run(&mut d, 250);
    }
    d.hal_mut().adc[0] = Some(3000);
    run(&mut d, 500);
    d.clear_fault();
    hold(&mut d, u16::MAX, 500);
    assert!(!d.hal().heater[0], "re-armed by a command alone");
    configure(&mut d, c).unwrap();
    let (f, _) = hold(&mut d, u16::MAX, 500);
    assert!(f.is_empty(), "{f:?}");
    assert!(d.hal().heater[0]);
}

#[test]
fn open_and_shorted_sensors_trip_the_range_check() {
    for (adc, above) in [(4095u16, true), (0u16, false)] {
        let mut d = dev();
        configure(&mut d, cfg(0)).unwrap();
        hold(&mut d, u16::MAX, 500);
        d.hal_mut().adc[0] = Some(adc);
        let (f, _) = hold(&mut d, u16::MAX, 500);
        assert_eq!(f[0].code, FaultCode::SensorRange, "{f:?}");
        assert_eq!(f[0].detail >> 31 == 1, above);
        assert!(!d.hal().heater[0]);
    }
}

#[test]
fn jumps_and_stuck_readings_fault() {
    let mut d = dev();
    configure(&mut d, cfg(0)).unwrap();
    hold(&mut d, 1000, 500);
    // Past the report due at 500 ms (taken up to one thermal slot, 200 us,
    // late), so the change falls on a report boundary.
    run(&mut d, 1);
    d.hal_mut().adc[0] = Some(3000 - 300); // -4800 raw in one report
    let (f, _) = hold(&mut d, 1000, 500);
    assert_eq!(f[0].code, FaultCode::SensorJump, "{f:?}");
    assert_eq!(f[0].detail, (48_000 << 16) | 43_200);

    let mut d = dev();
    let mut c = cfg(0);
    c.stuck_reports = 8;
    configure(&mut d, c).unwrap();
    // Identical readings with the heater off: not a fault.
    run(&mut d, 3000);
    assert!(d.fault().is_none());
    let (f, _) = hold(&mut d, 1000, 2500);
    assert_eq!(f[0].code, FaultCode::SensorStuck, "{f:?}");
}

#[test]
fn heating_without_rise_is_a_runaway() {
    let mut d = dev();
    configure(&mut d, cfg(0)).unwrap();
    // Rising reading (temperature up = raw down 100 per report at 16x):
    // no fault over 20 s at full duty.
    for i in 0..80u16 {
        d.hal_mut().adc[0] = Some(3000 - i * 7);
        let (f, _) = hold(&mut d, u16::MAX, 250);
        assert!(f.is_empty(), "{f:?}");
    }
    // Detached sensor: reading stays. Fault one 10 s window after the
    // last 300-raw movement (at most 3 reports before the rise stopped).
    let (f, _) = hold(&mut d, u16::MAX, 9000);
    assert!(f.is_empty(), "{f:?}");
    let (f, _) = hold(&mut d, u16::MAX, 1500);
    assert_eq!(f[0].code, FaultCode::HeatingStalled, "{f:?}");
    assert!(!d.hal().heater[0]);
    // Below the rule's duty the window does not run.
    let mut d = dev();
    configure(&mut d, cfg(0)).unwrap();
    let (f, _) = hold(&mut d, 30_000, 20_000);
    assert!(f.is_empty(), "{f:?}");
}

#[test]
fn stalled_adc_faults() {
    let mut d = dev();
    configure(&mut d, cfg(0)).unwrap();
    hold(&mut d, 1000, 500);
    d.hal_mut().adc[0] = None;
    let (f, r) = hold(&mut d, 1000, 750);
    assert_eq!(r[0].raw[0], RAW_INVALID);
    assert_eq!(f[0].code, FaultCode::SensorStale, "{f:?}");
}

/// A paced channel (an RTD converter, 3 readings a report here) reports
/// the rounded mean of its readings, at the ADC sums' scale; the ADC
/// channel beside it is untouched.
#[test]
fn a_paced_channel_reports_the_mean_of_its_readings() {
    let mut d = dev();
    d.hal_mut().pace = 5;
    // Popped from the end: report 1 is 30000, 30001, 30001; report 2 full
    // scale; the third has one reading, the fourth none.
    d.hal_mut().readings = std::vec![20_000, 65_520, 65_520, 65_520, 30_001, 30_001, 30_000];
    let (_, r) = run(&mut d, 1001);
    let got: Vec<(u16, u16)> = r.iter().map(|r| (r.raw[0], r.raw[1])).collect();
    assert_eq!(
        got,
        [
            (48_000, 30_001),
            (48_000, 65_520),
            (48_000, 20_000),
            (48_000, RAW_INVALID)
        ]
    );
}

/// A fault value (0 or full scale) among good readings is the whole report:
/// never a mean that looks like a temperature. Next to them a low and a
/// high reading are averaged as ever.
#[test]
fn a_fault_value_is_not_averaged_with_readings() {
    let mut d = dev();
    d.hal_mut().pace = 5;
    // Popped from the end, three a report.
    d.hal_mut().readings = std::vec![
        1, 1, 4, 65_518, 65_518, 65_518, 65_520, 29_570, 29_570, 29_570, 0, 29_570
    ];
    let (_, r) = run(&mut d, 1001);
    let got: Vec<u16> = r.iter().map(|r| r.raw[1]).collect();
    assert_eq!(got, [0, 65_520, 65_518, 2]);
}

/// No reading in two reports of a paced channel: `SensorStale` within
/// 500 ms plus the report it stopped in, the heater off. One report
/// without a reading is no fault.
#[test]
fn a_paced_channel_that_stops_is_stale() {
    let c = HeaterConfig {
        channel: 1,
        rising: true,
        raw_min: 10_000,
        raw_hot: 40_000,
        raw_max: 45_000,
        ..cfg(0)
    };
    let mut d = dev();
    d.hal_mut().pace = 5;
    d.hal_mut().readings = std::vec![30_000; 6];
    configure(&mut d, c).unwrap();
    // Reports come up to 200 us after their quarter second.
    set(&mut d, 0, 1000, 2000);
    let (f, r) = run(&mut d, 501);
    assert!(f.is_empty(), "{f:?}");
    assert_eq!(r[1].raw[1], 30_000);
    set(&mut d, 0, 1000, 2000);
    let (f, r) = run(&mut d, 250);
    assert!(f.is_empty(), "{f:?}");
    assert_eq!(r[0].raw[1], RAW_INVALID);
    let (f, _) = run(&mut d, 250);
    assert_eq!(f[0].code, FaultCode::SensorStale, "{f:?}");
    assert!(!d.hal().heater[0]);
}

/// Full scale and 0 on a paced channel are out of range at the next report.
#[test]
fn a_paced_channel_at_the_end_of_the_scale_is_out_of_range() {
    for end in [65_520, 0] {
        let c = HeaterConfig {
            channel: 1,
            rising: true,
            raw_min: 10_000,
            raw_hot: 40_000,
            raw_max: 45_000,
            ..cfg(0)
        };
        let mut d = dev();
        d.hal_mut().pace = 5;
        d.hal_mut().readings = std::vec![end; 12];
        configure(&mut d, c).unwrap();
        set(&mut d, 0, 1000, 2000);
        let (f, _) = run(&mut d, 251);
        assert_eq!(f[0].code, FaultCode::SensorRange, "{f:?}");
        assert!(!d.hal().heater[0]);
    }
}

#[test]
fn host_loss_and_disconnect_turn_heaters_off() {
    let mut d = dev();
    configure(&mut d, cfg(0)).unwrap();
    set(&mut d, 0, u16::MAX, 2000);
    run(&mut d, 10);
    assert!(d.hal().heater[0]);
    d.host_link_lost();
    assert!(!d.hal().heater[0]);
    assert_eq!(d.fault().unwrap().code, FaultCode::HostLost);

    // Host timeout with the deadline kept fresh but no other message:
    // the heater topic counts as host traffic, so use a bare poll loop.
    let mut d = dev();
    configure(&mut d, cfg(0)).unwrap();
    let mut o = out();
    send(
        &mut d,
        &mut o,
        HostTimeoutEp::REQ_ID,
        &Some(HostTimeout::Millis(1000)),
    );
    set(&mut d, 0, u16::MAX, 3000);
    for _ in 0..(1100 * 1000 / 50) {
        d.hal_mut().now = d.hal().now.wrapping_add(50);
        d.tick(&mut o);
    }
    assert!(!d.hal().heater[0]);
    let f = d.fault().unwrap();
    assert_eq!(
        (f.code, f.severity),
        (FaultCode::HostLost, Severity::Shutdown)
    );
}

#[test]
fn any_latched_fault_turns_heaters_off() {
    let mut d = dev();
    configure(&mut d, cfg(0)).unwrap();
    set(&mut d, 0, u16::MAX, 2000);
    run(&mut d, 10);
    assert!(d.hal().heater[0]);
    d.raise_fault(Fault {
        source: FaultSource::Motor(0),
        code: FaultCode::Late,
        severity: Severity::StopMotion,
        tick: 0,
        detail: 0,
    });
    assert!(!d.hal().heater[0]);
}

/// Looser variants of `cfg(0)`, one limit each.
fn looser() -> [HeaterConfig; 5] {
    let mut hotter = cfg(0);
    hotter.raw_hot = 7_000; // NTC: lower = hotter
    let mut wider = cfg(0);
    wider.raw_max = 65_000;
    let mut slower = cfg(0);
    slower.runaway.window_ms = 20_000;
    let mut chan = cfg(0);
    chan.channel = 1;
    let mut period = cfg(0);
    period.pwm_period_ms = 200;
    [hotter, wider, slower, chan, period]
}

#[test]
fn limits_cannot_be_loosened_while_on() {
    let mut d = dev();
    configure(&mut d, cfg(0)).unwrap();
    set(&mut d, 0, u16::MAX, 2000);
    run(&mut d, 10);
    assert!(d.hal().heater[0]);
    for c in looser() {
        assert_eq!(configure(&mut d, c), Err(ThermalError::WouldWeaken));
    }
    // Lowering the max temperature (stricter) is allowed while on and
    // keeps the heater running at its duty.
    let mut cooler = cfg(0);
    cooler.raw_hot = 9_000;
    assert_eq!(configure(&mut d, cooler), Ok(()));
    run(&mut d, 10);
    assert!(d.hal().heater[0]);
    let (_, r) = run(&mut d, 300);
    assert_eq!(r.last().unwrap().duty[0], u16::MAX);
    assert_eq!(r.last().unwrap().armed & 1, 1);
}

#[test]
fn an_off_heater_takes_a_looser_configuration() {
    // Idle (commanded off, still configured and armed): every looser
    // configuration replaces the old one.
    for c in looser() {
        let mut d = dev();
        configure(&mut d, cfg(0)).unwrap();
        set(&mut d, 0, u16::MAX, 2000);
        run(&mut d, 10);
        set(&mut d, 0, 0, 2000);
        run(&mut d, 10);
        assert!(!d.hal().heater[0]);
        assert_eq!(configure(&mut d, c), Ok(()), "{c:?}");
        // Armed with the new limits: it heats on command.
        set(&mut d, 0, u16::MAX, 2000);
        run(&mut d, 10);
        assert!(d.hal().heater[0], "{c:?}");
    }
    // A session that ended (host loss, then a new host: the device keeps
    // the old configuration, disarmed): the next host's looser
    // configuration is accepted without a reset (K-628).
    for case in 0..2 {
        let mut d = dev();
        configure(&mut d, cfg(0)).unwrap();
        set(&mut d, 0, u16::MAX, 2000);
        run(&mut d, 10);
        match case {
            0 => d.host_link_lost(),
            _ => d.supervisor_lost(),
        }
        assert!(!d.hal().heater[0]);
        d.clear_fault();
        let mut o = out();
        send(&mut d, &mut o, ThermalInfoEp::REQ_ID, &());
        let i = o.all::<ThermalInfo>(ThermalInfoEp::RESP_ID)[0];
        assert_eq!(i.configured & 1, 1, "the old configuration is kept");
        assert_eq!(configure(&mut d, looser()[0]), Ok(()), "case {case}");
        set(&mut d, 0, u16::MAX, 2000);
        run(&mut d, 10);
        assert!(d.hal().heater[0], "case {case}");
    }
}

#[test]
fn reconfiguring_an_off_heater_starts_fresh_checks() {
    // Jump check: the reading before the reconfiguration is forgotten.
    // Control first: the same step with no reconfiguration faults.
    for reconfigure in [false, true] {
        let mut d = dev();
        configure(&mut d, cfg(0)).unwrap();
        run(&mut d, 501);
        d.hal_mut().adc[0] = Some(3000 - 300); // -4800 raw in one report
        if reconfigure {
            assert_eq!(configure(&mut d, looser()[1]), Ok(()));
        }
        let (f, _) = run(&mut d, 500);
        if reconfigure {
            assert!(f.is_empty(), "{f:?}");
        } else {
            assert_eq!(f[0].code, FaultCode::SensorJump, "{f:?}");
        }
    }
    // Stale count: invalid readings before the reconfiguration do not
    // count towards the new configuration's stale fault.
    let mut d = dev();
    configure(&mut d, cfg(0)).unwrap();
    run(&mut d, 501);
    d.hal_mut().adc[0] = None;
    // One invalid report (the stale fault takes two in a row).
    let (_, r) = run(&mut d, 250);
    assert_eq!(r.iter().filter(|r| r.raw[0] == RAW_INVALID).count(), 1);
    assert!(d.fault().is_none());
    assert_eq!(configure(&mut d, looser()[1]), Ok(()));
    // The next invalid report is the first for the new configuration...
    let (f, r) = run(&mut d, 250);
    assert_eq!(r.iter().filter(|r| r.raw[0] == RAW_INVALID).count(), 1);
    assert!(f.is_empty(), "{f:?}");
    // ...and the one after it faults.
    let (f, _) = run(&mut d, 250);
    assert_eq!(f[0].code, FaultCode::SensorStale, "{f:?}");
}

#[test]
fn reconfiguring_mid_period_leaves_the_pin_consistent() {
    // Commanded off while the PWM pin is high, reconfigured before the
    // next PWM step: the pin still goes low.
    let mut d = dev();
    configure(&mut d, cfg(0)).unwrap();
    set(&mut d, 0, u16::MAX, 2000);
    run(&mut d, 10);
    assert!(d.hal().heater[0]);
    set(&mut d, 0, 0, 2000);
    assert_eq!(configure(&mut d, looser()[0]), Ok(()));
    let mut o = out();
    // One thermal slot (every 4th motion tick), well before a re-assert.
    for _ in 0..4 {
        d.hal_mut().now = d.hal().now.wrapping_add(50);
        d.tick(&mut o);
    }
    assert!(!d.hal().heater[0]);
}

#[test]
fn device_caps_on_the_rules() {
    let mut d = dev();
    let mut c = cfg(0);
    c.runaway.window_ms = 120_001;
    assert_eq!(configure(&mut d, c), Err(ThermalError::BadLimits));
    let mut c = cfg(0);
    c.stuck_reports = 0;
    assert_eq!(configure(&mut d, c), Err(ThermalError::BadLimits));
    let mut c = cfg(0);
    c.max_jump = 65_520 / 4 + 1;
    assert_eq!(configure(&mut d, c), Err(ThermalError::BadLimits));
    let mut c = cfg(0);
    c.runaway.window_ms = 120_000;
    c.max_jump = 65_520 / 4;
    assert_eq!(configure(&mut d, c), Ok(()));
}

#[test]
fn no_watchdog_no_heating_fans_still_work() {
    let hal = Mock {
        now: 1000,
        adc: [Some(3000), Some(3000)],
        ..Mock::default()
    };
    let mut d: Dev = Device::new(
        hal,
        Config {
            board_hash: 0,
            link: LinkKind::Virtual,
            tick_rate_hz: HZ,
            motion_tick_ticks: 50,
            max_segment_order: 3,
            max_message: BUF as u16,
            max_steps_per_tick: 8,
            bootloader: BootloaderKind::Simulated,
            reset_cause: ResetCause::default(),
            watchdog: false,
            bench: false,
        },
    );
    assert_eq!(configure(&mut d, cfg(0)), Err(ThermalError::NoWatchdog));
    set(&mut d, 0, u16::MAX, 2000);
    run(&mut d, 10);
    assert!(!d.hal().heater[0]);
    // The build-time user override lets it heat, and says so.
    d.hal_mut().override_wdg = true;
    let mut o = out();
    send(&mut d, &mut o, ThermalInfoEp::REQ_ID, &());
    let i = o.all::<ThermalInfo>(ThermalInfoEp::RESP_ID)[0];
    assert!(!i.watchdog && i.heat_without_watchdog);
    assert_eq!(configure(&mut d, cfg(0)), Ok(()));
    d.hal_mut().override_wdg = false;
    let mut o = out();
    send(
        &mut d,
        &mut o,
        PwmSetTopic::TOPIC_ID,
        &PwmSet {
            output: 0,
            duty: u16::MAX,
        },
    );
    run(&mut d, 20);
    assert!(d.hal().pwm[0]);
}

#[test]
fn stale_commands_after_a_fault_or_host_loss_do_not_reheat() {
    for case in 0..3 {
        let mut d = dev();
        configure(&mut d, cfg(0)).unwrap();
        set(&mut d, 0, u16::MAX, 2000);
        run(&mut d, 10);
        assert!(d.hal().heater[0]);
        match case {
            0 => d.raise_fault(Fault {
                source: FaultSource::Motor(0),
                code: FaultCode::Late,
                severity: Severity::StopMotion,
                tick: 0,
                detail: 0,
            }),
            1 => d.host_link_lost(),
            _ => d.supervisor_lost(),
        }
        assert!(!d.hal().heater[0]);
        d.clear_fault();
        // The stale command that was in flight arrives now.
        set(&mut d, 0, u16::MAX, 2000);
        run(&mut d, 50);
        assert!(!d.hal().heater[0], "case {case}: stale command re-heated");
        // Configuring while faulted is refused; after the clear it arms.
        configure(&mut d, cfg(0)).unwrap();
        set(&mut d, 0, u16::MAX, 2000);
        run(&mut d, 10);
        assert!(d.hal().heater[0], "case {case}");
    }
    let mut d = dev();
    d.supervisor_lost();
    assert_eq!(configure(&mut d, cfg(0)), Err(ThermalError::Faulted));
}

#[test]
fn wide_adc_has_no_channels() {
    // 16 x 13-bit conversions do not fit the raw sum: the device offers
    // no channels rather than wrong values.
    let mut d = dev();
    d.hal_mut().bits = Some(13);
    let mut o = out();
    send(&mut d, &mut o, ThermalInfoEp::REQ_ID, &());
    assert_eq!(
        o.all::<ThermalInfo>(ThermalInfoEp::RESP_ID)[0].adc_channels,
        0
    );
    assert_eq!(configure(&mut d, cfg(0)), Err(ThermalError::NoSuchChannel));
}

/// A sensor that fails while the hotend is hot must not stop its heat-sink
/// fan: an open NTC (and a shorted RTD) reads cold, a stalled ADC nothing.
#[test]
fn linked_fan_is_forced_on_by_a_failed_sensor() {
    for rising in [false, true] {
        // (reading of a cold but working sensor, one past the cold limit)
        let (cold, failed) = if rising { (100, 0) } else { (3_900, 4_095) };
        for bad in [Some(failed), None] {
            let mut d = dev();
            d.hal_mut().adc[0] = Some(cold);
            let mut c = cfg(0);
            c.rising = rising;
            c.raw_hot = if rising { 60_000 } else { 8_000 };
            assert_eq!(configure(&mut d, c), Ok(()));
            let mut o = out();
            send(
                &mut d,
                &mut o,
                PwmConfigEp::REQ_ID,
                &PwmConfig {
                    output: 1,
                    max_duty: u16::MAX,
                    link: Some(FanLink {
                        channel: 0,
                        rising,
                        raw_on: 40_000,
                        duty: u16::MAX,
                    }),
                },
            );
            assert_eq!(o.all::<ThermalResult>(PwmConfigEp::RESP_ID)[0], Ok(()));
            let (_, r) = run(&mut d, 501);
            assert_eq!(r[1].outputs_forced, 0, "cold, rising {rising}");
            d.hal_mut().adc[0] = bad;
            let (_, r) = run(&mut d, 501);
            assert_eq!(r[1].outputs_forced, 2, "{bad:?}, rising {rising}");
            assert!(d.hal().pwm[1]);
        }
    }
}

#[test]
fn linked_fan_is_forced_on_while_hot() {
    let mut d = dev();
    let mut o = out();
    send(
        &mut d,
        &mut o,
        PwmConfigEp::REQ_ID,
        &PwmConfig {
            output: 1,
            max_duty: u16::MAX,
            link: Some(FanLink {
                channel: 0,
                rising: false,
                raw_on: 40_000,
                duty: u16::MAX,
            }),
        },
    );
    assert_eq!(o.all::<ThermalResult>(PwmConfigEp::RESP_ID)[0], Ok(()));
    // 501 ms: the second report is taken up to one thermal slot late.
    let (_, r) = run(&mut d, 501);
    assert_eq!(r[1].outputs_forced, 0);
    assert!(!d.hal().pwm[1]);
    d.hal_mut().adc[0] = Some(2000); // 32 000 raw: hotter than 40 000
    let (_, r) = run(&mut d, 501);
    assert_eq!(r[1].outputs_forced, 2);
    assert!(d.hal().pwm[1]);
    // A host command for half duty does not stop the forced fan.
    send(
        &mut d,
        &mut o,
        PwmSetTopic::TOPIC_ID,
        &PwmSet { output: 1, duty: 0 },
    );
    run(&mut d, 100);
    assert!(d.hal().pwm[1]);
    // Unforced fan follows the command.
    send(
        &mut d,
        &mut o,
        PwmSetTopic::TOPIC_ID,
        &PwmSet {
            output: 0,
            duty: u16::MAX,
        },
    );
    run(&mut d, 20);
    assert!(d.hal().pwm[0]);
}

#[test]
fn bootloader_entry_turns_heaters_off() {
    let mut d = dev_with(
        Mock {
            now: 1000,
            adc: [Some(3000), Some(3000)],
            ..Mock::default()
        },
        BootloaderKind::Katapult,
    );
    configure(&mut d, cfg(0)).unwrap();
    set(&mut d, 0, u16::MAX, 2000);
    run(&mut d, 10);
    assert!(d.hal().heater[0]);
    let mut o = out();
    send(
        &mut d,
        &mut o,
        BootloaderEnterEp::REQ_ID,
        &BootloaderEnter {
            magic: BOOTLOADER_MAGIC,
        },
    );
    assert!(o.all::<BootloaderResult>(BootloaderEnterEp::RESP_ID)[0].is_ok());
    assert!(d.bootloader_pending());
    assert!(!d.hal().heater[0]);
}

#[test]
fn motion_stall_then_resume_keeps_heaters_off_and_fans_right() {
    let mut d = dev();
    configure(&mut d, cfg(0)).unwrap();
    // Heat-sink fan linked to channel 0, forced on (hot reading).
    let mut o = out();
    send(
        &mut d,
        &mut o,
        PwmConfigEp::REQ_ID,
        &PwmConfig {
            output: 1,
            max_duty: u16::MAX,
            link: Some(FanLink {
                channel: 0,
                rising: false,
                raw_on: 60_000,
                duty: u16::MAX,
            }),
        },
    );
    set(&mut d, 0, u16::MAX, 2000);
    run(&mut d, 500);
    assert!(d.hal().heater[0] && d.hal().pwm[1]);
    // The supervisor forces every pin safe (register writes behind
    // fw-core's back) and reports the stall.
    d.hal_mut().heater[0] = false;
    d.hal_mut().pwm[1] = false;
    d.motion_stalled();
    d.motion_stalled(); // repeated by a per-period caller: raised once
    // The motion tick resumes: the heater stays off (disarmed), the
    // forced fan is re-asserted on, within one ADC sample (15.6 ms).
    let (f, _) = run(&mut d, 20);
    assert_eq!(
        f.iter()
            .filter(|f| f.code == FaultCode::MotionStalled)
            .count(),
        1,
        "{f:?}"
    );
    assert!(!d.hal().heater[0]);
    assert!(d.hal().pwm[1], "fan level re-asserted");
    set(&mut d, 0, u16::MAX, 2000);
    run(&mut d, 100);
    assert!(!d.hal().heater[0], "stale command after the stall");
    // A pin flipped behind fw-core's back is corrected within a sample.
    d.hal_mut().pwm[1] = false;
    run(&mut d, 20);
    assert!(d.hal().pwm[1]);
}

#[test]
fn supervisor_lost_is_raised_once_even_with_another_fault_latched() {
    let mut d = dev();
    d.raise_fault(Fault {
        source: FaultSource::Motor(0),
        code: FaultCode::Late,
        severity: Severity::StopMotion,
        tick: 0,
        detail: 0,
    });
    for _ in 0..100 {
        d.supervisor_lost();
    }
    let mut o = out();
    d.poll(&mut o);
    let f = o.all::<Fault>(FaultTopic::TOPIC_ID);
    assert_eq!(
        f.iter()
            .filter(|f| f.code == FaultCode::SupervisorLost)
            .count(),
        1,
        "{f:?}"
    );
}

/// CAN has no disconnect event: a dead link (cable unplugged, host
/// stopped, controller bus-off) just means no more frames. The heater
/// deadline and the host-loss timer, both run from `poll`, must still act.
#[test]
fn dead_can_link_heater_deadline_and_host_loss_still_act() {
    use crate::can_port::{CanPort, Queued};
    use kiseki_link::can::Fragmenter;
    use kiseki_link::can_discovery::Msg;

    const KEY: u64 = 0x0102_0304_0506;
    let mut d = dev();
    let mut port = CanPort::new(KEY, 99);
    port.on_frame(&Msg::Assign { node: 0, key: KEY }.to_frame(), false);
    while port.next_frame().is_some() {
        port.tx_done();
    }
    let mut host = Fragmenter::new(0x100);
    // Deliver host messages over CAN frames only.
    let mut over_can = |d: &mut Dev, port: &mut CanPort, body: &dyn Fn(&mut [u8]) -> usize| {
        let mut buf = [0u8; BUF];
        let n = body(&mut buf);
        let mut o = out();
        for f in host.frames(&buf[..n]).unwrap() {
            let r = port.on_frame(&f, d.host_active());
            if let Some(len) = r.message {
                let msg = port.message()[..len].to_vec();
                d.handle(&msg, &mut o);
            }
        }
        for m in o.0 {
            // Replies go out as frames (and are simply never acknowledged).
            assert_eq!(port.queue_message(&m), Queued::Queued);
            while port.next_frame().is_some() {
                port.tx_failed();
            }
        }
    };
    over_can(&mut d, &mut port, &|b| {
        encode(
            b,
            HostTimeoutEp::REQ_ID,
            1,
            &Some(HostTimeout::Millis(1000)),
        )
        .unwrap()
    });
    let c = cfg(0);
    over_can(&mut d, &mut port, &|b| {
        encode(b, HeaterConfigEp::REQ_ID, 2, &c).unwrap()
    });
    let until = d.hal().now.wrapping_add(2000 * (HZ / 1000));
    over_can(&mut d, &mut port, &|b| {
        encode(
            b,
            HeaterSetTopic::TOPIC_ID,
            3,
            &HeaterSet {
                heater: 0,
                duty: u16::MAX,
                until,
            },
        )
        .unwrap()
    });
    assert!(d.host_active());
    let mut o = out();
    d.hal_mut().now = d.hal().now.wrapping_add(50);
    d.poll(&mut o);
    assert!(d.hal().heater[0]);
    // The host is gone: no node frame arrives any more, but discovery
    // traffic from other hosts or passive scans goes on (every 10 ms a
    // QUERY of each scope, EDDY_PROBE, READ_ID, TWIN and an unforced RESET for
    // our key), handled exactly as the firmware does. None of it may keep
    // the device alive. Within the 1 s host-loss timeout (shorter than the
    // 2 s heater deadline) the heater is off.
    let off_at = dead_window(&mut d, &mut port, KEY, &mut o, 1100);
    // Host watch runs every 8th motion tick: up to 8 x 50 us after the
    // timeout (was 50 us with the check in every tick).
    assert!(off_at <= 1_000_450, "off after {off_at} us");
    assert!(!d.host_active());
    assert_eq!(d.fault().unwrap().code, FaultCode::HostLost);

    // With the host-loss timeout off, the heater deadline alone ends it,
    // again under discovery traffic (the unforced RESET is refused for
    // ever: with the timeout off the host counts as alive).
    let mut d = dev();
    let mut port = CanPort::new(KEY, 99);
    port.on_frame(&Msg::Assign { node: 0, key: KEY }.to_frame(), false);
    while port.next_frame().is_some() {
        port.tx_done();
    }
    let mut host = Fragmenter::new(0x100);
    let mut over_can = |d: &mut Dev, port: &mut CanPort, body: &dyn Fn(&mut [u8]) -> usize| {
        let mut buf = [0u8; BUF];
        let n = body(&mut buf);
        let mut o = out();
        for f in host.frames(&buf[..n]).unwrap() {
            let r = port.on_frame(&f, d.host_active());
            if let Some(len) = r.message {
                let msg = port.message()[..len].to_vec();
                d.handle(&msg, &mut o);
            }
        }
    };
    over_can(&mut d, &mut port, &|b| {
        encode(b, HostTimeoutEp::REQ_ID, 1, &Some(HostTimeout::Off)).unwrap()
    });
    over_can(&mut d, &mut port, &|b| {
        encode(b, HeaterConfigEp::REQ_ID, 2, &c).unwrap()
    });
    let until = d.hal().now.wrapping_add(2000 * (HZ / 1000));
    over_can(&mut d, &mut port, &|b| {
        encode(
            b,
            HeaterSetTopic::TOPIC_ID,
            3,
            &HeaterSet {
                heater: 0,
                duty: u16::MAX,
                until,
            },
        )
        .unwrap()
    });
    let mut o2 = out();
    d.hal_mut().now = d.hal().now.wrapping_add(50);
    d.poll(&mut o2);
    assert!(d.hal().heater[0]);
    let off_at = dead_window(&mut d, &mut port, KEY, &mut o2, 2100);
    assert!(off_at <= 2_000_050, "off after {off_at} us");
    assert_eq!(port.node().node(), Some(0), "unforced reset accepted");
}

/// Run `ms` of 50 us motion ticks with no host frame but discovery traffic
/// for `key` every 10 ms; the board code's reaction to a dropped node id
/// (`host_link_lost`) included. Returns when (us) the heater went off.
fn dead_window(
    d: &mut Dev,
    port: &mut crate::can_port::CanPort,
    key: u64,
    o: &mut Out,
    ms: u32,
) -> u32 {
    use kiseki_link::can_discovery::{Msg, Scope};
    let noise = [
        Msg::Query {
            scope: Scope::Unassigned,
            k: 0,
            prefix: 0,
        },
        Msg::Query {
            scope: Scope::All,
            k: 0,
            prefix: 0,
        },
        Msg::Query {
            scope: Scope::Assigned,
            k: 0,
            prefix: 0,
        },
        Msg::Probe { key },
        Msg::ReadId { key },
        Msg::Twin { round: 3, key },
        Msg::Reset { force: false },
    ];
    let mut off_at = None;
    for i in 0..(ms * 1000 / 50) {
        if i % 200 == 0 {
            for m in &noise {
                let r = port.on_frame(&m.to_frame(), d.host_active());
                assert_eq!(r.message, None, "discovery reached the device");
                if r.forgotten {
                    // Only possible once the host-loss timer has acted.
                    assert!(!d.host_active() && !d.hal().heater[0]);
                    d.host_link_lost();
                }
            }
            // Replies leave (nobody needs them here).
            while port.next_frame().is_some() {
                port.tx_done();
            }
        }
        d.hal_mut().now = d.hal().now.wrapping_add(50);
        d.tick(o);
        if off_at.is_none() && !d.hal().heater[0] {
            off_at = Some(i * 50);
        }
    }
    off_at.expect("heater still on with the CAN link dead")
}

/// `tick_overrun`: heaters off, Shutdown latched over an older fault, never
/// cleared, heating refused; the fault goes out on the next `handle` (the
/// firmware no longer polls); bootloader entry still works.
#[test]
fn tick_overrun_locks_out_until_reset() {
    let mut d = dev();
    configure(&mut d, cfg(0)).unwrap();
    set(&mut d, 0, u16::MAX, 2000);
    run(&mut d, 10);
    assert!(d.hal().heater[0]);
    d.supervisor_lost();
    d.tick_overrun(777);
    assert!(!d.hal().heater[0]);
    assert!(d.locked_out());
    let f = d.fault().unwrap();
    assert_eq!(
        (f.code, f.severity, f.detail),
        (FaultCode::TickOverrun, Severity::Shutdown, 777)
    );
    // No poll from here on: identify answers and flushes the faults.
    let mut o = out();
    send(&mut d, &mut o, Identify::REQ_ID, &());
    assert_eq!(o.all::<Identity>(Identify::RESP_ID).len(), 1);
    let faults = o.all::<Fault>(FaultTopic::TOPIC_ID);
    assert!(
        faults.iter().any(|f| f.code == FaultCode::TickOverrun),
        "{faults:?}"
    );
    // ClearFault clears nothing; heating stays refused.
    let mut o = out();
    send(&mut d, &mut o, ClearFaultEp::REQ_ID, &());
    assert_eq!(
        o.all::<ClearFaultAck>(ClearFaultEp::RESP_ID)[0].cleared,
        None
    );
    assert!(d.clear_fault().is_none());
    assert_eq!(d.fault().unwrap().code, FaultCode::TickOverrun);
    assert_eq!(configure(&mut d, cfg(0)), Err(ThermalError::Faulted));
    set(&mut d, 0, u16::MAX, 2000);
    assert!(!d.hal().heater[0]);
    // The way out: the bootloader.
    let mut o = out();
    send(
        &mut d,
        &mut o,
        BootloaderEnterEp::REQ_ID,
        &BootloaderEnter {
            magic: BOOTLOADER_MAGIC,
        },
    );
    assert!(o.all::<BootloaderResult>(BootloaderEnterEp::RESP_ID)[0].is_ok());
    assert!(d.bootloader_pending());
}

/// After a `tick_overrun` trip the refused requests have no effect even if
/// the device keeps being ticked (the firmware stops ticking it; this
/// drives `tick`, the thermal chore and `poll` on purpose so the refusal
/// itself is what is tested): a fan command does not start a fan, a heater
/// command does not heat, and the configure requests answer `Faulted`.
#[test]
fn refused_requests_after_a_trip_have_no_effect() {
    let mut d = dev();
    configure(&mut d, cfg(0)).unwrap();
    run(&mut d, 10);
    assert!(!d.hal().pwm[0] && !d.hal().pwm[1]);
    d.tick_overrun(1);
    let mut o = out();
    for output in 0..2 {
        send(
            &mut d,
            &mut o,
            PwmSetTopic::TOPIC_ID,
            &PwmSet {
                output,
                duty: u16::MAX,
            },
        );
    }
    send(
        &mut d,
        &mut o,
        PwmConfigEp::REQ_ID,
        &PwmConfig {
            output: 0,
            max_duty: u16::MAX,
            link: None,
        },
    );
    assert_eq!(
        o.all::<ThermalResult>(PwmConfigEp::RESP_ID)[..],
        [Err(ThermalError::Faulted)]
    );
    set(&mut d, 0, u16::MAX, 2000);
    assert_eq!(configure(&mut d, cfg(1)), Err(ThermalError::Faulted));
    // Several fan periods (10 ms) and two reports, through every entry
    // point that runs the thermal chore.
    let mut o = out();
    for i in 0..(600 * HZ / 1000 / 50) {
        d.hal_mut().now = d.hal().now.wrapping_add(50);
        let now = d.hal().now;
        match i % 3 {
            0 => {
                d.tick(&mut o);
            }
            1 => d.housekeeping(Chore::Thermal, now, &mut o),
            _ => d.poll(&mut o),
        }
        assert!(!d.hal().pwm[0] && !d.hal().pwm[1], "fan on at step {i}");
        assert!(!d.hal().heater[0] && !d.hal().heater[1], "heater on at {i}");
    }
}

#[test]
fn lock_out_with_polling_keeps_heating_refused() {
    let mut d = dev();
    configure(&mut d, cfg(0)).unwrap();
    set(&mut d, 0, u16::MAX, 2000);
    run(&mut d, 10);
    assert!(d.hal().heater[0]);
    d.lock_out(kiseki_proto::Fault {
        source: kiseki_proto::FaultSource::System,
        code: FaultCode::InterruptPriority,
        severity: Severity::Shutdown,
        tick: 0,
        detail: 5,
    });
    assert!(!d.hal().heater[0]);
    assert!(d.locked_out());
    // Board code keeps polling (unlike a tick overrun): still refused.
    run(&mut d, 10);
    assert!(d.clear_fault().is_none());
    assert_eq!(configure(&mut d, cfg(0)), Err(ThermalError::Faulted));
    set(&mut d, 0, u16::MAX, 2000);
    run(&mut d, 10);
    assert!(!d.hal().heater[0]);
    assert_eq!(d.fault().unwrap().code, FaultCode::InterruptPriority);
}

// ------------------------------------------------------------ contexts
//
// Safety-table rows of `docs/dev/05-firmware-architecture.md`,
// asserted on the cores directly (without the step-2 wrapper's settle), so
// they hold when the cores run in separate contexts.

fn heating() -> Dev {
    let mut d = dev();
    configure(&mut d, cfg(0)).unwrap();
    set(&mut d, 0, u16::MAX, 2000);
    run(&mut d, 10);
    assert!(d.hal().heater[0]);
    d
}

/// Row "motion fault turns heaters off": at once, by M's own pin writes,
/// before H has run; H disarms on its next run.
#[test]
fn ctx_motion_fault_turns_heater_pins_off_before_h_runs() {
    let mut d = heating();
    let f = Fault {
        source: FaultSource::Motor(0),
        code: FaultCode::QueueUnderrun,
        severity: Severity::StopMotion,
        tick: 0,
        detail: 0,
    };
    {
        let mut mp = d.sh.motion();
        d.m.raise(&mut d.hal, &mut mp, f);
    }
    assert!(!d.hal.heater[0], "pin off at once by M");
    // H's next run (no settle in between) disarms: the heater stays off.
    run(&mut d, 5);
    assert!(!d.hal().heater[0]);
    assert!(configure(&mut d, cfg(0)).is_err(), "faulted: refused");
}

/// Row "link lost": L forces the heater pins off itself, at once (user
/// decision 2026-11-28), before H runs.
#[test]
fn ctx_link_lost_forces_heater_pins_off_in_l() {
    let mut d = heating();
    {
        let mut lp = d.sh.link();
        d.l.host_link_lost(&mut d.hal, &mut lp);
    }
    assert!(!d.hal.heater[0]);
    run(&mut d, 5);
    assert!(!d.hal().heater[0]);
}

/// Row "write, then check": H turning a heater on while a heater-off
/// request it has not absorbed is pending writes it off again at once.
#[test]
fn ctx_h_write_then_check_undoes_an_on_write_after_a_pending_off() {
    let mut d = heating();
    // Pin forced low and a heater-off announced by L, H not yet run.
    {
        let lp = d.sh.link();
        lp.lw().stop_req(lp.tok(), &[crate::shared::STOP_HEAT]);
    }
    d.hal.heater[0] = false;
    // Run H's thermal chore without its absorb: the PWM's on-write is
    // checked against the pending request.
    for _ in 0..40 {
        d.hal.now = d.hal.now.wrapping_add(50);
        let now = d.hal.now;
        let mut hp = d.sh.house();
        d.h.housekeeping(Chore::Thermal, now, &mut d.hal, &mut hp);
        assert!(!d.hal.heater[0], "never left on");
    }
}

/// Row "thermal fault stops motors": H's stop word reaches M on M's next
/// run (one motion tick), whatever H does in between.
#[test]
fn ctx_h_stop_word_reaches_m_next_tick() {
    let mut d = heating();
    {
        let hp = d.sh.house();
        hp.hw().stop_req(hp.tok(), &[crate::shared::STOP_MOTION]);
    }
    let mut o = out();
    {
        let mut mp = d.sh.motion();
        assert!(d.m.absorb(&mut d.hal, &mut mp, &mut o, 0));
        // Seen once only.
        assert!(!d.m.absorb(&mut d.hal, &mut mp, &mut o, 0));
    }
}

/// The eddy probe cell: a reader racing the writer on another thread gets
/// either a consistent copy or nothing, never a torn one (under Miri:
/// also data-race free).
#[test]
#[allow(clippy::disallowed_methods)] // a real second thread: the point of the test
fn ctx_seq_cell_never_returns_a_torn_value() {
    use crate::shared::SeqCell;
    let cell = SeqCell::<3>::new();
    let n: u32 = if cfg!(miri) { 200 } else { 20_000 };
    std::thread::scope(|s| {
        s.spawn(|| {
            for v in 0..n {
                cell.write_for_test([v, !v, v.rotate_left(5)]);
            }
        });
        let mut seen = 0;
        for _ in 0..n {
            if let Some([a, b, c]) = cell.read() {
                if [a, b, c] == [0, 0, 0] {
                    continue; // never written yet
                }
                assert_eq!((b, c), (!a, a.rotate_left(5)));
                seen += 1;
            }
        }
        let _ = seen;
    });
}

/// A boot-check lock-out per cause (board code latches it before the
/// first poll, as the firmware does): heating refused, `ClearFault`
/// clears nothing and sends the fault again ahead of its ack.
#[test]
fn boot_check_lock_out_per_cause_resends_on_clear() {
    use kiseki_proto::boot_check as bc;
    for cause in [
        bc::RCC_RESET,
        bc::HSE_START,
        bc::HSE_COUNT,
        bc::CRYSTAL_BEFORE,
        bc::TICK_CLOCK,
        bc::HSI_COUNT,
        bc::CRYSTAL_AFTER,
        bc::USB_SUPPLY,
    ] {
        let mut d = dev();
        let detail = bc::detail(cause, 1234);
        d.lock_out(Fault {
            source: kiseki_proto::FaultSource::System,
            code: FaultCode::BootCheck,
            severity: Severity::Shutdown,
            tick: 0,
            detail,
        });
        run(&mut d, 5);
        assert_eq!(configure(&mut d, cfg(0)), Err(ThermalError::Faulted));
        let mut o = out();
        send(&mut d, &mut o, ClearFaultEp::REQ_ID, &());
        assert_eq!(
            o.all::<ClearFaultAck>(ClearFaultEp::RESP_ID)[0].cleared,
            None
        );
        let faults = o.all::<Fault>(FaultTopic::TOPIC_ID);
        assert!(
            faults
                .iter()
                .any(|f| f.code == FaultCode::BootCheck && f.detail == detail),
            "cause {cause}: {faults:?}"
        );
        assert_eq!(d.fault().unwrap().detail, detail);
    }
}

#[cfg(feature = "bench")]
#[test]
fn bench_image_refuses_heater_and_fan_requests_but_still_reports() {
    let mut d = dev();
    d.cfg_mut().bench = true;
    assert_eq!(configure(&mut d, cfg(0)), Err(ThermalError::Bench));
    let mut o = out();
    send(
        &mut d,
        &mut o,
        PwmConfigEp::REQ_ID,
        &PwmConfig {
            output: 0,
            max_duty: u16::MAX,
            link: None,
        },
    );
    assert_eq!(
        o.all::<ThermalResult>(PwmConfigEp::RESP_ID)[..],
        [Err(ThermalError::Bench)]
    );
    set(&mut d, 0, u16::MAX, 2000);
    send(
        &mut d,
        &mut o,
        PwmSetTopic::TOPIC_ID,
        &PwmSet {
            output: 0,
            duty: u16::MAX,
        },
    );
    let (f, r) = run(&mut d, 1001);
    assert!(f.is_empty());
    // The thermal chore samples and reports as in the normal image.
    assert_eq!(r.len(), 4);
    assert_eq!(r[1].raw[0], 48_000);
    assert!(
        r.iter()
            .all(|r| r.duty == [0; MAX_WIRE_HEATERS] && r.armed == 0)
    );
    assert!(!d.hal().heater.iter().any(|&h| h) && !d.hal().pwm.iter().any(|&f| f));
    // Dropped at the link: H never saw the heater command.
    assert_eq!(d.thermal_refused(), 0);
}

fn pwm_set(d: &mut Dev, output: u8, duty: u16) {
    let mut o = out();
    send(d, &mut o, PwmSetTopic::TOPIC_ID, &PwmSet { output, duty });
}

#[test]
fn hardware_pwm_fan_gets_the_duty_not_levels() {
    let mut d = dev();
    d.hal_mut().hw_pwm = [false, true];
    // Nothing commanded: the re-assertion at each ADC sample writes 0.
    run(&mut d, 20);
    assert_eq!(d.hal().pwm_duty[1], Some(0));
    for duty in [1u16, 257, 6_554, 32_768, 64_880, u16::MAX, 0] {
        pwm_set(&mut d, 1, duty);
        pwm_set(&mut d, 0, duty);
        run(&mut d, 5);
        assert_eq!(d.hal().pwm_duty[1], Some(duty), "{duty}");
    }
    // The hardware fan is never switched by software PWM; the software
    // fan next to it still is.
    assert_eq!(d.hal().soft_on_hw, 0);
    assert_eq!(d.hal().pwm_duty[0], None);
    pwm_set(&mut d, 0, u16::MAX);
    run(&mut d, 20);
    assert!(d.hal().pwm[0]);
    // Off and nothing owed: between ADC samples nothing is written (the
    // timer keeps the duty); one write per sample (15.6 ms) re-asserts it.
    pwm_set(&mut d, 0, 0);
    run(&mut d, 20);
    let w = d.hal().duty_writes;
    run(&mut d, 1_000);
    let per_s = d.hal().duty_writes - w;
    assert!((60..=68).contains(&per_s), "{per_s} writes in 1 s");
}

#[test]
fn hardware_pwm_fan_link_and_host_loss_as_software() {
    let mut d = dev();
    d.hal_mut().hw_pwm = [false, true];
    let mut o = out();
    send(
        &mut d,
        &mut o,
        PwmConfigEp::REQ_ID,
        &PwmConfig {
            output: 1,
            max_duty: u16::MAX,
            link: Some(FanLink {
                channel: 0,
                rising: false,
                raw_on: 40_000,
                duty: u16::MAX,
            }),
        },
    );
    pwm_set(&mut d, 1, 1_000);
    run(&mut d, 501);
    assert_eq!(d.hal().pwm_duty[1], Some(1_000));
    // Hot: forced to full whatever the command, as the software fan.
    d.hal_mut().adc[0] = Some(2000);
    let (_, r) = run(&mut d, 501);
    assert_eq!(r[1].outputs_forced, 2);
    assert_eq!(d.hal().pwm_duty[1], Some(u16::MAX));
    pwm_set(&mut d, 1, 0);
    run(&mut d, 100);
    assert_eq!(d.hal().pwm_duty[1], Some(u16::MAX));
    // Cool again: back to the commanded duty.
    d.hal_mut().adc[0] = Some(3000);
    run(&mut d, 501);
    assert_eq!(d.hal().pwm_duty[1], Some(0));
    // Host loss and a StopMotion fault leave fans as commanded (both
    // paths; the heat-sink fan keeps cooling): only heaters go off.
    pwm_set(&mut d, 1, 20_000);
    run(&mut d, 20);
    d.host_link_lost();
    run(&mut d, 50);
    assert_eq!(d.hal().pwm_duty[1], Some(20_000));
    assert_eq!(d.hal().soft_on_hw, 0);
}

/// A link duty below full (the fan's `max-power` and `on-duty`): held at
/// that duty while hot, a higher command still wins, a lower one does not
/// lower it, and it stays held with the host gone.
#[test]
fn fan_link_holds_its_own_duty() {
    let mut d = dev();
    d.hal_mut().hw_pwm = [false, true];
    let mut o = out();
    send(
        &mut d,
        &mut o,
        PwmConfigEp::REQ_ID,
        &PwmConfig {
            output: 1,
            max_duty: u16::MAX,
            link: Some(FanLink {
                channel: 0,
                rising: false,
                raw_on: 40_000,
                duty: 30_000,
            }),
        },
    );
    assert_eq!(o.all::<ThermalResult>(PwmConfigEp::RESP_ID)[0], Ok(()));
    pwm_set(&mut d, 1, 1_000);
    run(&mut d, 501);
    assert_eq!(d.hal().pwm_duty[1], Some(1_000));
    d.hal_mut().adc[0] = Some(2000); // hot
    let (_, r) = run(&mut d, 501);
    assert_eq!(r[1].outputs_forced, 2);
    assert_eq!(d.hal().pwm_duty[1], Some(30_000));
    pwm_set(&mut d, 1, 50_000);
    run(&mut d, 20);
    assert_eq!(d.hal().pwm_duty[1], Some(50_000), "a higher command wins");
    pwm_set(&mut d, 1, 0);
    run(&mut d, 20);
    assert_eq!(d.hal().pwm_duty[1], Some(30_000), "held at the link duty");
    // The host gone for real: no keepalive past the host timeout.
    tick_no_host(&mut d, HOST_TIMEOUT_DEFAULT_MS + 500);
    assert!(!d.host_active());
    assert_eq!(d.hal().pwm_duty[1], Some(30_000), "held without the host");
    // Cool again: back to the command.
    d.hal_mut().adc[0] = Some(3000);
    run(&mut d, 501);
    assert_eq!(d.hal().pwm_duty[1], Some(0));
}

/// Tick for `ms` without any host message (no keepalive), at a 50 us
/// motion tick; returns the software-PWM on-share of output 1.
fn tick_no_host(d: &mut Dev, ms: u32) -> f64 {
    let mut o = out();
    let steps = ms * (HZ / 1000) / 50;
    let mut on = 0u32;
    for _ in 0..steps {
        d.hal_mut().now = d.hal().now.wrapping_add(50);
        d.tick(&mut o);
        on += u32::from(d.hal().pwm[1]);
    }
    f64::from(on) / f64::from(steps)
}

fn pwm_config(d: &mut Dev, max_duty: u16, link_duty: Option<u16>) -> ThermalResult {
    let mut o = out();
    send(
        d,
        &mut o,
        PwmConfigEp::REQ_ID,
        &PwmConfig {
            output: 1,
            max_duty,
            link: link_duty.map(|duty| FanLink {
                channel: 0,
                rising: false,
                raw_on: 40_000,
                duty,
            }),
        },
    );
    o.all::<ThermalResult>(PwmConfigEp::RESP_ID)[0]
}

/// Software PWM with the host really gone (no keepalive past the host
/// timeout): the held on-share stays at the link's duty, for duties from
/// the smallest to full.
#[test]
fn soft_pwm_fan_link_holds_its_duty_with_the_host_gone() {
    for duty in [1u16, 6_554, 19_661, 32_768, 58_982, u16::MAX] {
        let mut d = dev();
        assert_eq!(pwm_config(&mut d, u16::MAX, Some(duty)), Ok(()));
        d.hal_mut().adc[0] = Some(2000); // hot
        run(&mut d, 501);
        tick_no_host(&mut d, HOST_TIMEOUT_DEFAULT_MS + 500);
        assert!(!d.host_active(), "host still active");
        let share = tick_no_host(&mut d, 3000);
        let want = f64::from(duty) / 65_535.0;
        assert!(
            (share - want).abs() < 0.02,
            "duty {duty}: share {share}, want {want}"
        );
    }
}

/// A link that would hold the output at duty 0 (link duty 0, or a cap of
/// 0) is refused, and the output keeps its previous configuration.
#[test]
fn fan_link_holding_nothing_is_refused() {
    let mut d = dev();
    d.hal_mut().hw_pwm = [false, true];
    assert_eq!(
        pwm_config(&mut d, u16::MAX, Some(0)),
        Err(ThermalError::BadLimits)
    );
    assert_eq!(
        pwm_config(&mut d, 0, Some(40_000)),
        Err(ThermalError::BadLimits)
    );
    // Nothing was armed: hot, the output stays at its command (0).
    d.hal_mut().adc[0] = Some(2000);
    let (_, r) = run(&mut d, 501);
    assert_eq!(r[1].outputs_forced, 0);
    assert_eq!(d.hal().pwm_duty[1], Some(0));
    // A cap of 0 without a link is a valid (always off) output.
    assert_eq!(pwm_config(&mut d, 0, None), Ok(()));
}

/// `max_duty` caps every duty of the output: a command above it, the
/// link's duty above it, with hardware and software PWM; a new
/// configuration replaces the cap.
#[test]
fn pwm_max_duty_caps_command_and_link() {
    // Hardware PWM.
    let mut d = dev();
    d.hal_mut().hw_pwm = [false, true];
    assert_eq!(pwm_config(&mut d, 30_000, Some(u16::MAX)), Ok(()));
    pwm_set(&mut d, 1, u16::MAX);
    run(&mut d, 20);
    assert_eq!(d.hal().pwm_duty[1], Some(30_000), "command capped");
    pwm_set(&mut d, 1, 10_000);
    run(&mut d, 20);
    assert_eq!(d.hal().pwm_duty[1], Some(10_000), "below the cap: as sent");
    d.hal_mut().adc[0] = Some(2000); // hot
    let (_, r) = run(&mut d, 501);
    assert_eq!(r[1].outputs_forced, 2);
    assert_eq!(d.hal().pwm_duty[1], Some(30_000), "link duty capped");
    tick_no_host(&mut d, HOST_TIMEOUT_DEFAULT_MS + 500);
    assert!(!d.host_active());
    assert_eq!(
        d.hal().pwm_duty[1],
        Some(30_000),
        "capped with the host gone"
    );
    // Software PWM: the on-share follows the cap.
    let mut d = dev();
    assert_eq!(pwm_config(&mut d, 19_661, Some(u16::MAX)), Ok(()));
    pwm_set(&mut d, 1, u16::MAX);
    let share = tick_no_host(&mut d, 1000);
    assert!((share - 0.3).abs() < 0.02, "commanded share {share}");
    d.hal_mut().adc[0] = Some(2000);
    run(&mut d, 501);
    pwm_set(&mut d, 1, 0);
    tick_no_host(&mut d, HOST_TIMEOUT_DEFAULT_MS + 500);
    assert!(!d.host_active());
    let share = tick_no_host(&mut d, 3000);
    assert!((share - 0.3).abs() < 0.02, "held share {share}");
}

/// A link replaced while hot takes effect at once; removed, the output
/// returns to its command.
#[test]
fn fan_link_replaced_while_hot() {
    let mut d = dev();
    d.hal_mut().hw_pwm = [false, true];
    assert_eq!(pwm_config(&mut d, u16::MAX, Some(60_000)), Ok(()));
    d.hal_mut().adc[0] = Some(2000);
    run(&mut d, 501);
    assert_eq!(d.hal().pwm_duty[1], Some(60_000));
    assert_eq!(pwm_config(&mut d, u16::MAX, Some(20_000)), Ok(()));
    run(&mut d, 5);
    assert_eq!(d.hal().pwm_duty[1], Some(20_000));
    assert_eq!(pwm_config(&mut d, u16::MAX, None), Ok(()));
    run(&mut d, 5);
    assert_eq!(d.hal().pwm_duty[1], Some(0));
}
